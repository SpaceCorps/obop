//! Query pushdown to the database (D76): `list`, `search` and the input of an aggregate are
//! evaluated by PostgreSQL instead of over every record of the model in memory.
//!
//! The grammar and the policy stay here. `Query::parse` is still the only parser; [`lower`] turns
//! its conditions and order into a `QuerySpec` of `obop-storage`, and [`rule`] compiles the
//! caller's row rule into the same `WHERE`. Storage never sees the registry or the caller.
//!
//! A call takes one of three strategies, counted in [`metrics`]:
//!
//! * `Push`: everything in SQL. The database filters, orders, pages and counts, and only the page
//!   is read.
//! * `Finish`: a condition or an order key cannot be evaluated in the database exactly as in
//!   memory (a computed field, a `bucket`, `contains` without ICU, a text order in a language
//!   without a collation). The database applies every other condition and the rule and returns
//!   at most the candidate cap of records; `Query::apply`, the oracle itself, finishes them. More
//!   candidates than the cap is an error that asks for a narrower filter, never a truncation.
//! * `Oracle`: the path of D49, unchanged: the switch is off, the store answers nothing (memory,
//!   SQLite), a name is not an identifier, the rule has a branch this package does not compile
//!   (a computed `public_field`; the over-fetch of D76 is the next package), or the database
//!   raised a data exception.
//!
//! A name of a filter, an order or an aggregate may be a path across up to three references
//! (D105 Decision 6): each hop is a `LEFT JOIN` whose `ON` holds the target model's row rule for
//! the caller, so a record the caller may not see is an empty value and the row stays. A computed
//! field that is exactly one child aggregate is a correlated subquery over the children the
//! caller may see (Decision 8). What does not lower is finished in memory, where `engine::paths`
//! reads the paths into the rows first.
//!
//! Defence in depth: the rows the database returns are checked by the gate (`Gate::visible`),
//! the definition of the row rule, before anything is shown. A row the gate refuses means the
//! compiled rule and the gate disagree: the call falls back to the oracle (with
//! `OBOP_QUERY_STRICT=1`, which the tests set, it fails), is counted and is logged by model, never
//! by value. That catches a row shown wrongly; a row hidden wrongly is what the differential
//! test and shadow mode look for.
//!
//! Text rules (D76 Decision 5). On PostgreSQL with the switch `on`, text follows the database:
//! the order, the ranges and `contains` of text and long text fields are those of a collation of
//! the database, which `OBOP_QUERY_COLLATION` names (`default`, the database's own collation, is
//! the default). A pushed query has the collation in its SQL (`COLLATE`, `ILIKE`); `Finish` and
//! `Oracle` ask the database for the order and the matches of the strings they evaluate
//! (`collate::DbRules`), so every strategy gives the database's answer. Equality and `in` are
//! byte equality under both rules, since the collation must be deterministic. With
//! `OBOP_QUERY_COLLATION=obop`, text follows obop's own rules (`collate::TextOrder`, Rust's
//! `to_lowercase`, byte order for ranges), which memory and SQLite always keep; the pushdown then
//! uses the `obop_l1_<tag>` collations and ICU's `lower()`, which order and fold as those rules
//! do. The switch `off` is D49 unchanged, and `shadow` answers with obop's rules and compares the
//! database's answer with it, so it measures what switching on changes.
//!
//! Settings (read once, when the dispatcher is made): `OBOP_QUERY_PUSHDOWN` = `off` (the
//! default), `on` or `shadow`; `OBOP_QUERY_COLLATION` (`default`, a collation name, or `obop`);
//! `OBOP_QUERY_CANDIDATE_CAP` (20,000; 0 = no cap); `OBOP_QUERY_SHADOW_PERCENT` (100);
//! `OBOP_QUERY_STRICT` (`1` makes a data exception, a disagreement of the gate and a missing
//! collation an error).

pub(crate) mod lookup;
pub(crate) mod lower;
pub(crate) mod rule;

use crate::Value;
use crate::collate::{DbRules, TextOrder};
use crate::engine::access::Gate;
use crate::engine::computed::Computer;
use crate::engine::effects::lookup_fn;
use crate::engine::unit::Plain;
use crate::engine::{Actor, Engine};
use crate::paging::Found;
use crate::query::{Query, TotalMode, slot_of};
use obop_registry::ModelDef;
use obop_storage::spec::{
    CollName, CollTag, CollationProbe, Ident, Pred, QueryCaps, QuerySpec, Total,
};
use obop_storage::{Backend, Fields};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, RwLock};

/// The default of `OBOP_QUERY_CANDIDATE_CAP`.
pub const DEFAULT_CANDIDATE_CAP: u64 = 20_000;

/// `OBOP_QUERY_PUSHDOWN`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// The in-memory evaluator only (the default).
    Off,
    /// The database answers what it can.
    On,
    /// Both run and their answers are compared; the in-memory answer is returned.
    Shadow,
}

impl Mode {
    /// The value of `OBOP_QUERY_PUSHDOWN`: unset or empty is `off`.
    pub fn parse(v: Option<&str>) -> Result<Mode, String> {
        match v.map(str::trim).filter(|v| !v.is_empty()) {
            None => Ok(Mode::Off),
            Some(v) => match v.to_ascii_lowercase().as_str() {
                "off" => Ok(Mode::Off),
                "on" => Ok(Mode::On),
                "shadow" => Ok(Mode::Shadow),
                _ => Err(format!(
                    "OBOP_QUERY_PUSHDOWN: {v:?} is not on, off or shadow"
                )),
            },
        }
    }

    fn code(self) -> u8 {
        match self {
            Mode::Off => 0,
            Mode::On => 1,
            Mode::Shadow => 2,
        }
    }

    fn of(code: u8) -> Mode {
        match code {
            1 => Mode::On,
            2 => Mode::Shadow,
            _ => Mode::Off,
        }
    }
}

/// `OBOP_QUERY_COLLATION`: whose text rules text follows on PostgreSQL with the switch on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextRules {
    /// The database's: a collation of the database (`default`, the one it was created with, or
    /// a named one). The default.
    Database(CollName),
    /// obop's own, the rules of memory and SQLite.
    Obop,
}

impl TextRules {
    /// The value of `OBOP_QUERY_COLLATION`: unset or empty is `default`.
    pub fn parse(v: Option<&str>) -> Result<TextRules, String> {
        match v.map(str::trim).filter(|v| !v.is_empty()) {
            None => Ok(TextRules::Database(CollName::database_default())),
            Some(v) if v.eq_ignore_ascii_case("obop") => Ok(TextRules::Obop),
            // The words `default` and `obop` are settings, not collation names: any case.
            Some(v) if v.eq_ignore_ascii_case("default") => {
                Ok(TextRules::Database(CollName::database_default()))
            }
            Some(v) => CollName::new(v).map(TextRules::Database).map_err(|e| {
                format!("OBOP_QUERY_COLLATION: {v:?} is not default, obop or a collation name: {e}")
            }),
        }
    }

    /// The collation of the database's rules.
    pub fn collation(&self) -> Option<&CollName> {
        match self {
            TextRules::Database(c) => Some(c),
            TextRules::Obop => None,
        }
    }
}

/// The settings of the pushdown of one dispatcher, and what it learnt about its stores.
pub struct Settings {
    mode: AtomicU8,
    text: RwLock<TextRules>,
    cap: AtomicU64,
    shadow_percent: AtomicU8,
    strict: AtomicBool,
    sampled: AtomicU64,
    /// When the last check of a store's query support failed (seconds since the epoch), so a
    /// store that cannot be checked is asked again at most once a minute.
    check_failed_at: AtomicU64,
    /// `OBOP_QUERY_PAGING` (D78 Decision 7): the refusals and the default order of a call that
    /// pages.
    paging: AtomicBool,
    /// `OBOP_CHILD_TOTALS_IN_DATABASE` (D105 Decision 8, the owner's ruling of 2026-12-02, OR-46):
    /// the whole of Decision 8 (what a child total counts, a sum of no child, and the totals
    /// computed in the database). Off: child totals are what they were before D105.
    child_totals: AtomicBool,
    /// A test of the paths that compares the evaluator, with the switch off, with the database.
    #[cfg(test)]
    paths_whatever_the_mode: AtomicBool,
    /// `OBOP_SYNC_OVERLAP_MS` (D78 Decision 9).
    sync_overlap_ms: AtomicU64,
    /// The key ring of the server, which seals the cursors of paging (`Dispatcher::set_shared`).
    ring: RwLock<Option<obop_keys::KeyRing>>,
    /// The ring of a process that has none: random, so a cursor dies with the process.
    process_ring: std::sync::OnceLock<obop_keys::KeyRing>,
}

/// The default of `OBOP_SYNC_OVERLAP_MS`: the lock wait plus 5 s (D78 plan K11).
pub const DEFAULT_SYNC_OVERLAP_MS: u64 = 65_000;

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

impl Settings {
    /// The defaults: off, a cap of 20,000, every shadow call sampled, not strict.
    pub fn new() -> Settings {
        Settings {
            mode: AtomicU8::new(Mode::Off.code()),
            text: RwLock::new(TextRules::Database(CollName::database_default())),
            cap: AtomicU64::new(DEFAULT_CANDIDATE_CAP),
            shadow_percent: AtomicU8::new(100),
            strict: AtomicBool::new(false),
            sampled: AtomicU64::new(0),
            check_failed_at: AtomicU64::new(0),
            paging: AtomicBool::new(false),
            child_totals: AtomicBool::new(false),
            #[cfg(test)]
            paths_whatever_the_mode: AtomicBool::new(false),
            sync_overlap_ms: AtomicU64::new(DEFAULT_SYNC_OVERLAP_MS),
            ring: RwLock::new(None),
            process_ring: std::sync::OnceLock::new(),
        }
    }

    /// The settings of the environment. A value that is not valid is reported on standard error
    /// and the default is kept (the default is the in-memory path, which is always correct).
    pub fn from_env() -> Settings {
        let s = Settings::new();
        match Mode::parse(env("OBOP_QUERY_PUSHDOWN").as_deref()) {
            Ok(m) => s.set_mode(m),
            Err(e) => eprintln!("{e}; the query pushdown stays off"),
        }
        match TextRules::parse(env("OBOP_QUERY_COLLATION").as_deref()) {
            Ok(t) => s.set_text_rules(t),
            Err(e) => {
                // A name that cannot be a collation: the pushdown stays off rather than follow
                // rules the operator did not name.
                eprintln!("{e}; the query pushdown stays off");
                s.set_mode(Mode::Off);
            }
        }
        if let Some(v) = env("OBOP_QUERY_CANDIDATE_CAP").filter(|v| !v.trim().is_empty()) {
            match v.trim().parse::<u64>() {
                Ok(n) => s.set_candidate_cap(n),
                Err(_) => eprintln!(
                    "OBOP_QUERY_CANDIDATE_CAP: {v:?} is not a whole number; the cap stays {DEFAULT_CANDIDATE_CAP}"
                ),
            }
        }
        if let Some(v) = env("OBOP_QUERY_SHADOW_PERCENT").filter(|v| !v.trim().is_empty()) {
            match v.trim().parse::<u8>() {
                Ok(n) if n <= 100 => s.set_shadow_percent(n),
                _ => eprintln!(
                    "OBOP_QUERY_SHADOW_PERCENT: {v:?} is not a whole number from 0 to 100; it stays 100"
                ),
            }
        }
        s.set_strict(env("OBOP_QUERY_STRICT").is_some_and(|v| v.trim() == "1"));
        match env("OBOP_QUERY_PAGING")
            .map(|v| v.trim().to_ascii_lowercase())
            .as_deref()
        {
            None | Some("" | "off") => {}
            Some("on") => s.set_paging(true),
            Some(v) => eprintln!("OBOP_QUERY_PAGING: {v:?} is not on or off; paging stays off"),
        }
        match env("OBOP_CHILD_TOTALS_IN_DATABASE")
            .map(|v| v.trim().to_ascii_lowercase())
            .as_deref()
        {
            None | Some("" | "off") => {}
            Some("on") => s.set_child_totals(true),
            Some(v) => eprintln!(
                "OBOP_CHILD_TOTALS_IN_DATABASE: {v:?} is not on or off; child totals stay as they were"
            ),
        }
        if let Some(v) = env("OBOP_SYNC_OVERLAP_MS").filter(|v| !v.trim().is_empty()) {
            match v.trim().parse::<u64>() {
                Ok(n) => s.set_sync_overlap_ms(n),
                Err(_) => eprintln!(
                    "OBOP_SYNC_OVERLAP_MS: {v:?} is not a whole number; it stays {DEFAULT_SYNC_OVERLAP_MS}"
                ),
            }
        }
        s
    }

    /// The start check of the platform zone (D105 Decision 4 (c), Q185, the owner's ruling of
    /// 2026-12-02 on section 6). Under the database's rules (the switch on, the text rules not
    /// `obop`) PostgreSQL's zone data is the reference for a bucket, so a platform zone
    /// (`OBOP_ZONE`) that `pg_timezone_names` does not list stops the start, naming the zone.
    /// Nothing is asked when the switch is off or in shadow, under `OBOP_QUERY_COLLATION=obop`,
    /// or of a store that has no such view (memory, SQLite).
    pub fn check_platform_zone(&self, backend: &dyn Backend, zone: &str) -> Result<(), String> {
        if self.mode() != Mode::On || self.text_rules().collation().is_none() {
            return Ok(());
        }
        match backend.unknown_time_zones(&[zone.to_string()]) {
            Ok(None) => Ok(()),
            Ok(Some(missing)) if missing.is_empty() => Ok(()),
            Ok(Some(_)) => Err(format!(
                "OBOP_ZONE: the time zone {zone:?} is not in the database's pg_timezone_names, and \
                 under the database's rules (OBOP_QUERY_PUSHDOWN=on) its zone data decides the \
                 buckets of an aggregate. Name a zone the database lists, or turn the pushdown off"
            )),
            Err(e) => Err(format!(
                "OBOP_ZONE: the database could not be asked whether it lists the time zone \
                 {zone:?}: {e}"
            )),
        }
    }

    /// `OBOP_QUERY_PAGING`: on means the refusals of D78 Decision 7 and the default order by id
    /// of a call that pages.
    pub fn paging(&self) -> bool {
        self.paging.load(Relaxed)
    }
    pub fn set_paging(&self, on: bool) {
        self.paging.store(on, Relaxed);
    }
    /// `OBOP_CHILD_TOTALS_IN_DATABASE` (D105 Decision 8): on means a computed child total counts
    /// only the children the reader may see, a sum of no child is empty (Q195), a reference
    /// filter counts the caller's children (Q198), and the totals a statement can compute are
    /// computed in the database (Q197). Off, the default, changes nothing of today's totals.
    pub fn child_totals(&self) -> bool {
        self.child_totals.load(Relaxed)
    }
    pub fn set_child_totals(&self, on: bool) {
        self.child_totals.store(on, Relaxed);
    }
    /// Paths in a filter, an order, a group key or a measure (D105 Decision 6) are a field of the
    /// call only while `OBOP_QUERY_PUSHDOWN` is `on`; otherwise a path is a field that does not
    /// exist, as it is on a server of an older release (Q199 asks the owner whether they may
    /// answer with the switch off: until he rules, they do not). `shadow` measures and does not
    /// widen what a caller may ask.
    pub fn paths(&self) -> bool {
        #[cfg(test)]
        if self.paths_whatever_the_mode.load(Relaxed) {
            return true;
        }
        self.mode() == Mode::On
    }
    /// For the tests that compare the evaluator with the switch off to the database.
    #[cfg(test)]
    pub(crate) fn set_paths_whatever_the_mode(&self, on: bool) {
        self.paths_whatever_the_mode.store(on, Relaxed);
    }
    /// `OBOP_SYNC_OVERLAP_MS`.
    pub fn sync_overlap_ms(&self) -> u64 {
        self.sync_overlap_ms.load(Relaxed)
    }
    pub fn set_sync_overlap_ms(&self, n: u64) {
        self.sync_overlap_ms
            .store(n.min(i64::MAX as u64 / 2_000), Relaxed);
    }
    /// The key ring that seals cursors (the dispatcher's, once the server has set it).
    pub fn set_ring(&self, ring: obop_keys::KeyRing) {
        *self.ring.write().unwrap_or_else(|e| e.into_inner()) = Some(ring);
    }
    /// The ring that seals cursors: the server's when it has a key, else one of this process
    /// alone (a cursor then dies with the process, which is all an embedded instance needs).
    pub(crate) fn cursor_ring(&self) -> obop_keys::KeyRing {
        if let Some(r) = self
            .ring
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .filter(|r| r.current().is_some())
        {
            return r.clone();
        }
        self.process_ring
            .get_or_init(|| {
                let secret = obop_keys::hex(&obop_keys::random::<32>());
                obop_keys::KeyRing::from_secrets(&secret, &[]).unwrap_or_default()
            })
            .clone()
    }

    pub fn mode(&self) -> Mode {
        Mode::of(self.mode.load(Relaxed))
    }
    pub fn set_mode(&self, m: Mode) {
        self.mode.store(m.code(), Relaxed);
    }
    pub fn text_rules(&self) -> TextRules {
        self.text.read().unwrap_or_else(|e| e.into_inner()).clone()
    }
    pub fn set_text_rules(&self, t: TextRules) {
        *self.text.write().unwrap_or_else(|e| e.into_inner()) = t;
    }
    /// The candidate cap; `None` is no cap.
    pub fn candidate_cap(&self) -> Option<u64> {
        Some(self.cap.load(Relaxed)).filter(|n| *n > 0)
    }
    /// `0` is no cap; a cap beyond what the database can take is the largest it can.
    pub fn set_candidate_cap(&self, n: u64) {
        self.cap.store(n.min(i64::MAX as u64 - 1), Relaxed);
    }
    pub fn set_shadow_percent(&self, p: u8) {
        self.shadow_percent.store(p.min(100), Relaxed);
    }
    pub fn strict(&self) -> bool {
        self.strict.load(Relaxed)
    }
    pub fn set_strict(&self, on: bool) {
        self.strict.store(on, Relaxed);
    }

    /// Is this shadow call one of the sampled ones?
    fn sample(&self) -> bool {
        let p = u64::from(self.shadow_percent.load(Relaxed));
        let n = self.sampled.fetch_add(1, Relaxed);
        (n % 100) < p
    }

    /// What `backend` answers. The store remembers it; the first call checks it (the collations
    /// and their probe, and the collation of the database's text rules). Until a check
    /// succeeds, `contains` and text order are not pushed.
    pub(crate) fn caps(&self, backend: &dyn Backend) -> QueryCaps {
        let caps = backend.query_caps();
        let rules = self.text_rules();
        let want = rules.collation();
        let asked = want.is_none_or(|w| caps.database.as_ref().is_some_and(|(c, _)| c == w));
        if !caps.pushdown || (caps.checked && asked) {
            return caps;
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let failed = self.check_failed_at.load(Relaxed);
        if failed != 0 && now < failed + 60 {
            return caps;
        }
        let probe = CollationProbe {
            expected: probe().expected.clone(),
            database: want.cloned(),
        };
        match backend.ensure_query_support(&probe) {
            Ok(c) => c,
            Err(e) => {
                self.check_failed_at.store(now.max(1), Relaxed);
                eprintln!("query pushdown: the store's query support could not be checked: {e}");
                caps
            }
        }
    }
}

/// The settings of the environment ([`Settings::from_env`]), so every dispatcher reads the switch.
impl Default for Settings {
    fn default() -> Self {
        Settings::from_env()
    }
}

/// The strings the collations are probed with, sorted per tag by the order of `collate`:
/// letters with and without marks in both cases, the letters the eight languages order apart
/// (`å ä ö ø æ ł ñ ß ç ch ll`), digit runs, punctuation, space and other scripts.
const PROBE: &[&str] = &[
    "", "a", "A", "á", "à", "â", "ä", "Ä", "å", "Å", "æ", "b", "c", "ç", "č", "ch", "cz", "d", "e",
    "é", "è", "ê", "h", "l", "ł", "ll", "m", "n", "ñ", "o", "ö", "ø", "œ", "p", "s", "ś", "ß",
    "ss", "t", "u", "ü", "v", "w", "x", "y", "z", "ź", "ż", "þ", "item 2", "item 10", "Item 1",
    "a b", "a-b", "ab", "_x", "0", "9", "10", "1.5", "α", "ж", "zz", "Zebra", "zebra",
];

pub(crate) fn probe() -> &'static CollationProbe {
    static P: std::sync::OnceLock<CollationProbe> = std::sync::OnceLock::new();
    P.get_or_init(|| CollationProbe {
        expected: CollTag::ALL
            .iter()
            .map(|t| (*t, expected_order(*t, PROBE)))
            .collect(),
        database: None,
    })
}

/// `strings` in the order of `collate::TextOrder` for the language of `tag`.
pub(crate) fn expected_order(tag: CollTag, strings: &[&str]) -> Vec<String> {
    let locale = match tag {
        CollTag::Und => None,
        t => t.tag().parse::<icu_locale::Locale>().ok(),
    };
    let order = TextOrder::new(locale.as_ref());
    let mut v: Vec<String> = strings.iter().map(|s| s.to_string()).collect();
    v.sort_by(|a, b| order.compare(a, b));
    v.dedup();
    v
}

/// Which path a call took.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Strategy {
    Push,
    Finish,
    Oracle,
}

static PUSH: AtomicU64 = AtomicU64::new(0);
static FINISH: AtomicU64 = AtomicU64::new(0);
static ORACLE: AtomicU64 = AtomicU64::new(0);
static RULE_NOT_COMPILED: AtomicU64 = AtomicU64::new(0);
static NOT_ANSWERED: AtomicU64 = AtomicU64::new(0);
static GATE_REFUSED: AtomicU64 = AtomicU64::new(0);
static COLLATION_MISSING: AtomicU64 = AtomicU64::new(0);
static SHADOW_SAME: AtomicU64 = AtomicU64::new(0);
static SHADOW_DIFFERENT: AtomicU64 = AtomicU64::new(0);
static SHADOW_FAILED: AtomicU64 = AtomicU64::new(0);
static LOOKUP_PUSH: AtomicU64 = AtomicU64::new(0);
static LOOKUP_ORACLE: AtomicU64 = AtomicU64::new(0);

/// The counters of the pushdown since the process started (for `/metrics`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Metrics {
    /// Calls answered by each strategy while the switch was on or in shadow.
    pub push: u64,
    pub finish: u64,
    pub oracle: u64,
    /// Calls that took the oracle because the row rule has a branch that is not compiled.
    pub rule_not_compiled: u64,
    /// Calls the store did not answer (a data exception, a store without pushdown).
    pub not_answered: u64,
    /// Calls where the gate refused a row the database returned (a compiled rule that disagrees
    /// with the gate: always worth a look).
    pub gate_refused: u64,
    /// Calls answered with obop's own text rules because the collation of
    /// `OBOP_QUERY_COLLATION` is missing or not deterministic (always worth a look).
    pub collation_missing: u64,
    /// Shadow comparisons: equal, different, or the pushed side failed.
    pub shadow_same: u64,
    pub shadow_different: u64,
    pub shadow_failed: u64,
    /// Data exceptions of the database (each one fell back or, when strict, failed).
    pub data_exceptions: u64,
    /// Lookups by value (D76 Q9: the public site, a receipt, the sequence backfill, the sweep of
    /// idempotency answers) answered by the database, or by the whole-model read although the
    /// switch was on.
    pub lookup_push: u64,
    pub lookup_oracle: u64,
}

pub fn metrics() -> Metrics {
    Metrics {
        push: PUSH.load(Relaxed),
        finish: FINISH.load(Relaxed),
        oracle: ORACLE.load(Relaxed),
        rule_not_compiled: RULE_NOT_COMPILED.load(Relaxed),
        not_answered: NOT_ANSWERED.load(Relaxed),
        gate_refused: GATE_REFUSED.load(Relaxed),
        collation_missing: COLLATION_MISSING.load(Relaxed),
        shadow_same: SHADOW_SAME.load(Relaxed),
        shadow_different: SHADOW_DIFFERENT.load(Relaxed),
        shadow_failed: SHADOW_FAILED.load(Relaxed),
        data_exceptions: obop_storage::pg_query_data_exceptions(),
        lookup_push: LOOKUP_PUSH.load(Relaxed),
        lookup_oracle: LOOKUP_ORACLE.load(Relaxed),
    }
}

#[cfg(test)]
fn trace_strategy(s: Strategy) {
    trace::LAST.with(|c| c.set(Some(s)));
}

#[cfg(not(test))]
fn trace_strategy(_: Strategy) {}

fn took(s: Strategy) {
    match s {
        Strategy::Push => &PUSH,
        Strategy::Finish => &FINISH,
        Strategy::Oracle => &ORACLE,
    }
    .fetch_add(1, Relaxed);
    trace_strategy(s);
}

/// What a call becomes in the database.
struct Plan {
    spec: QuerySpec,
    strategy: Strategy,
    /// The collation of the database's text rules, which the memory side of `Finish` follows
    /// too; `None` under obop's own rules.
    coll: Option<CollName>,
    /// By condition index: in the spec, so the database checked it exactly.
    pushed: Vec<bool>,
    /// Every condition is in the spec: the database's filter is the query's filter.
    exact: bool,
}

impl Plan {
    /// The text rules of the memory side of the call.
    fn rules<'a>(&self, backend: &'a dyn Backend) -> Option<DbRules<'a>> {
        self.coll.clone().map(|coll| DbRules {
            backend,
            coll,
            skip: self.pushed.clone(),
        })
    }
}

/// The collation the call's text follows: `Ok(None)` under obop's own rules. A collation that
/// the store does not have (or that is not deterministic) sends the call to the oracle with
/// obop's own rules, counted and logged; strict, it is an error.
fn collation_of(eng: &Engine, caps: &QueryCaps) -> Result<Result<Option<CollName>, ()>, String> {
    match eng.pushdown.text_rules() {
        TextRules::Obop => Ok(Ok(None)),
        TextRules::Database(c) if caps.follows(&c) => Ok(Ok(Some(c))),
        TextRules::Database(c) => {
            COLLATION_MISSING.fetch_add(1, Relaxed);
            if eng.pushdown.strict() {
                return Err(format!(
                    "query pushdown: the collation {} of OBOP_QUERY_COLLATION is missing or not \
                     deterministic in this database",
                    c.sql()
                ));
            }
            Ok(Err(()))
        }
    }
}

/// The text rules of an answer from memory while the switch is on, on a store whose database
/// has the collation of `OBOP_QUERY_COLLATION`: the database's, with nothing pushed. `None`
/// (obop's own rules) everywhere else: the switch off or in shadow, memory and SQLite, or the
/// rules `obop`.
pub(crate) fn oracle_rules(eng: &Engine) -> Option<DbRules<'_>> {
    if eng.pushdown.mode() != Mode::On {
        return None;
    }
    let backend = eng.backend();
    let caps = eng.pushdown.caps(backend);
    let coll = eng.pushdown.text_rules().collation()?.clone();
    (caps.pushdown && caps.follows(&coll)).then_some(DbRules {
        backend,
        coll,
        skip: Vec::new(),
    })
}

/// The bound of a cursor as storage takes it: one value per order key that the database sorts
/// (a key of an image or a file has none, and an order of nothing else ends at the id, as in
/// `lower`). `Some(None)` when there is no bound; `None` when it cannot be expressed, and the call
/// takes the oracle.
fn storage_bound(q: &Query, keys: usize) -> Option<Option<obop_storage::spec::keyset::Bound>> {
    let Some(b) = &q.bound else {
        return Some(None);
    };
    let mut out = Vec::new();
    for (s, k) in q.order.iter().zip(&b.keys) {
        let id_field = s.field == "id";
        if !id_field && slot_of(&s.kind).is_none() {
            continue;
        }
        out.push(match k {
            None => None,
            Some(k) => Some(lower::val(&s.kind, id_field, k)?),
        });
    }
    if out.is_empty() && !q.order.is_empty() {
        out.push(Some(obop_storage::spec::Val::Text(b.id.clone())));
    }
    (out.len() == keys).then_some(Some(obop_storage::spec::keyset::Bound {
        keys: out,
        id: b.id.clone(),
    }))
}

fn plan(
    eng: &Engine,
    def: &ModelDef,
    q: &Query,
    actor: &Actor,
    caps: &QueryCaps,
    coll: Option<CollName>,
    aggregate: bool,
) -> Result<Plan, &'static str> {
    let model = Ident::new(def.name).map_err(|_| "the model name is not an identifier")?;
    let look = lookup_fn(eng);
    let rule = rule::compile(def, actor, &look).inspect_err(|_| {
        RULE_NOT_COMPILED.fetch_add(1, Relaxed);
    })?;
    let computed = |n: &str| def.computed_fields().any(|f| f.name == n);
    let parts = q.parts();
    let ctx = lower::Ctx {
        def,
        paths: q.paths(),
        look: &look,
        actor,
        computed: &computed,
        child_totals: eng.pushdown.child_totals(),
    };
    let mut joins = Vec::new();
    let lowered = lower::lower(&parts, caps, &ctx, &mut joins, coll.as_ref());
    let mut spec = QuerySpec::new(model);
    spec.filter = Pred::and(vec![rule, lowered.filter]);
    spec.joins = joins;
    spec.strict = eng.pushdown.strict();
    match lowered.order {
        Some(order) if lowered.exact && !aggregate => {
            spec.order = order;
            spec.id_order = q.by_id;
            spec.limit = parts.limit.map(|l| l as u64 + q.extra as u64);
            spec.offset = parts.offset as u64;
            spec.total = match q.total {
                TotalMode::None => Total::Skip,
                TotalMode::Estimate => Total::Estimate,
                // Exact up to 50,000, then the planner's estimate: D78 Decision 7, which only
                // `OBOP_QUERY_PAGING` switches on.
                TotalMode::Exact if eng.pushdown.paging() => {
                    Total::Capped(crate::paging::EXACT_TOTAL_UP_TO)
                }
                TotalMode::Exact => Total::Exact,
            };
            spec.after =
                storage_bound(q, spec.order.len()).ok_or("the cursor's bound is not pushed")?;
            Ok(Plan {
                spec,
                strategy: Strategy::Push,
                coll,
                pushed: lowered.pushed,
                exact: true,
            })
        }
        _ => {
            spec.total = Total::Skip;
            spec.cap = eng.pushdown.candidate_cap();
            Ok(Plan {
                spec,
                strategy: Strategy::Finish,
                coll,
                pushed: lowered.pushed,
                exact: lowered.exact,
            })
        }
    }
}

/// A test may send every call of its thread to the oracle while the switch is on, to compare
/// the database's text rules in SQL with the same rules in memory.
#[cfg(test)]
fn forced_oracle() -> bool {
    force::ORACLE.with(|c| c.get())
}

#[cfg(not(test))]
fn forced_oracle() -> bool {
    false
}

fn too_many(def: &ModelDef, cap: Option<u64>) -> String {
    format!(
        "{}: too many candidates: more than {} records meet the conditions the database can \
         check, and the rest of the query (a computed field, a bucket or a text order) is \
         evaluated after reading them; narrow the filter",
        def.name,
        cap.unwrap_or(0)
    )
}

/// The gate disagrees with the compiled rule about a row the database returned.
fn gate_refused(eng: &Engine, def: &ModelDef) -> Result<(), String> {
    GATE_REFUSED.fetch_add(1, Relaxed);
    eprintln!(
        "query pushdown: the row rule of {} compiled to SQL let through a record the gate \
         refuses; the query is answered in memory",
        def.name
    );
    if eng.pushdown.strict() {
        return Err(format!(
            "query pushdown: the compiled row rule of {} disagrees with the gate",
            def.name
        ));
    }
    Ok(())
}

/// `list` and `search` in the database: the rows of the page and the total, or `None` when the
/// call takes the oracle.
pub(crate) fn pushed_list(
    eng: &Engine,
    def: &Arc<ModelDef>,
    q: &Query,
    actor: &Actor,
) -> Result<Option<Found>, String> {
    let backend = eng.backend();
    let caps = eng.pushdown.caps(backend);
    if !caps.pushdown || forced_oracle() {
        took(Strategy::Oracle);
        return Ok(None);
    }
    let Ok(coll) = collation_of(eng, &caps)? else {
        took(Strategy::Oracle);
        return Ok(None);
    };
    let Ok(plan) = plan(eng, def, q, actor, &caps, coll, false) else {
        took(Strategy::Oracle);
        return Ok(None);
    };
    let Some(page) = backend.query(&plan.spec)? else {
        NOT_ANSWERED.fetch_add(1, Relaxed);
        took(Strategy::Oracle);
        return Ok(None);
    };
    if page.overflow {
        return Err(too_many(def, plan.spec.cap));
    }
    let reads = Plain(backend);
    let look = lookup_fn(eng);
    let gate = Gate::new(&reads, &look, actor);
    let mut rows = page.rows;
    if gate.restricts(def) && rows.iter().any(|(_, f)| !gate.visible(def, f)) {
        gate_refused(eng, def)?;
        took(Strategy::Oracle);
        return Ok(None);
    }
    let has_computed = def.computed_fields().next().is_some();
    let (rows, total, estimate) = match plan.strategy {
        Strategy::Push => {
            if has_computed {
                Computer::new(&reads, &look, rows.len() > 16)
                    .for_reader(eng, actor)
                    .fill_all(def, &mut rows);
            }
            (rows, page.total, page.total_is_estimate)
        }
        _ => {
            // The rest is the oracle's own path over the candidates, under the call's text rules.
            let db = plan.rules(backend);
            // The paths of the call are read into the candidates, as the oracle reads them.
            crate::engine::paths::fill(q, &reads, &look, actor, &mut rows)?;
            let needs_early =
                has_computed && q.touches(&|n| def.computed_fields().any(|f| f.name == n));
            let (mut page, total) = if needs_early {
                Computer::new(&reads, &look, rows.len() > 16)
                    .for_reader(eng, actor)
                    .fill_all(def, &mut rows);
                q.apply_rules(rows, db.as_ref())?
            } else {
                let (mut page, total) = q.apply_rules(rows, db.as_ref())?;
                if has_computed {
                    Computer::new(&reads, &look, page.len() > 16)
                        .for_reader(eng, actor)
                        .fill_all(def, &mut page);
                }
                (page, total)
            };
            crate::engine::paths::strip(&mut page);
            (page, Some(total as u64), false)
        }
    };
    took(plan.strategy);
    Ok(Some(Found {
        rows,
        total,
        estimate,
    }))
}

/// The groups and the total of `search` with an `aggregate`, over a scan the database filters,
/// or `None` when the call takes the oracle.
pub(crate) fn aggregate(
    eng: &Engine,
    def: &Arc<ModelDef>,
    q: &Query,
    actor: &Actor,
) -> Result<Option<(Vec<Value>, usize)>, String> {
    let backend = eng.backend();
    let caps = eng.pushdown.caps(backend);
    if !caps.pushdown || forced_oracle() {
        took(Strategy::Oracle);
        return Ok(None);
    }
    let Ok(coll) = collation_of(eng, &caps)? else {
        took(Strategy::Oracle);
        return Ok(None);
    };
    let Ok(plan) = plan(eng, def, q, actor, &caps, coll, true) else {
        took(Strategy::Oracle);
        return Ok(None);
    };
    let is_computed = |n: &str| def.computed_fields().any(|f| f.name == n);
    let look = lookup_fn(eng);
    let ctx = lower::Ctx {
        def,
        paths: q.paths(),
        look: &look,
        actor,
        computed: &is_computed,
        child_totals: eng.pushdown.child_totals(),
    };
    // Under the database's text rules an aggregate is one `GROUP BY` statement when every part
    // of it lowers (D105): the filter and the row rule, each key and each measure. The gate
    // cannot check the rows of a group, so what stands in for it is the differential test and
    // shadow mode.
    if let (true, Some(coll)) = (plan.exact, plan.coll.as_ref())
        && let Some(spec) = q.lower_aggregate(plan.spec.clone(), coll, &ctx)
    {
        match backend.aggregate_query(&spec)? {
            Some(page) if page.overflow => {
                return Err(format!(
                    "aggregate would produce more than {} groups; narrow the filter or group by a coarser field",
                    spec.max_groups
                ));
            }
            Some(page) => {
                let answer = q
                    .aggregate_answer(&page)
                    .ok_or("aggregate input could not be read")?;
                took(Strategy::Push);
                return answer.map(Some);
            }
            None => {
                NOT_ANSWERED.fetch_add(1, Relaxed);
            }
        }
    }
    let db = plan.rules(backend);
    let reads = Plain(backend);
    let gate = Gate::new(&reads, &look, actor);
    let loads = q.aggregate_fields().iter().any(|n| is_computed(n))
        || q.touches(&is_computed)
        || q.has_paths()
        || gate.reads_store(def);
    let result = if loads {
        // Computed fields must be evaluated and a rule that reads the store cannot run inside the
        // scan: the matching records are loaded first (only those, not the whole model).
        let mut rows: Vec<(String, Fields)> = Vec::new();
        let answered = backend.scan_query(&plan.spec, &mut |id, f| {
            rows.push((id.to_string(), f.clone()));
            Ok(true)
        })?;
        if !answered {
            NOT_ANSWERED.fetch_add(1, Relaxed);
            took(Strategy::Oracle);
            return Ok(None);
        }
        if gate.restricts(def) && rows.iter().any(|(_, f)| !gate.visible(def, f)) {
            gate_refused(eng, def)?;
            took(Strategy::Oracle);
            return Ok(None);
        }
        crate::engine::paths::fill(q, &reads, &look, actor, &mut rows)?;
        Computer::new(&reads, &look, rows.len() > 16)
            .for_reader(eng, actor)
            .fill_all(def, &mut rows);
        q.run_aggregate_rows(&rows, &|_| true, db.as_ref())
    } else {
        let refused = std::cell::Cell::new(false);
        let restricts = gate.restricts(def);
        let visible = |f: &Fields| {
            let v = !restricts || gate.visible(def, f);
            if !v {
                refused.set(true);
            }
            v
        };
        let mut answered = true;
        let r = q.run_aggregate_with(
            &mut |v| {
                answered = backend.scan_query(&plan.spec, v)?;
                Ok(())
            },
            &visible,
            db.as_ref(),
        );
        if !answered {
            NOT_ANSWERED.fetch_add(1, Relaxed);
            took(Strategy::Oracle);
            return Ok(None);
        }
        // The rows the gate refused were not counted, so the answer stands.
        if refused.get() {
            gate_refused(eng, def)?;
        }
        r
    };
    took(Strategy::Finish);
    match result {
        Some(r) => r.map(Some),
        None => Err("aggregate input could not be read".into()),
    }
}

/// Run the pushed-down form of a call in shadow mode and compare it with the oracle's answer,
/// which the caller returns whatever the comparison says. The model and the id of the first row
/// that differs are logged, never a value.
pub(crate) fn shadow(
    eng: &Engine,
    def: &ModelDef,
    oracle: &(Vec<Value>, usize),
    pushed: impl FnOnce() -> Result<Option<(Vec<Value>, usize)>, String>,
) {
    if !eng.pushdown.sample() {
        return;
    }
    match pushed() {
        Ok(None) => {}
        Ok(Some(p)) => match difference(oracle, &p) {
            None => {
                SHADOW_SAME.fetch_add(1, Relaxed);
            }
            Some(what) => {
                SHADOW_DIFFERENT.fetch_add(1, Relaxed);
                eprintln!(
                    "query pushdown shadow: {}: the database's answer differs from the \
                     in-memory one ({what}); a write between the two reads can explain it",
                    def.name
                );
            }
        },
        Err(e) => {
            SHADOW_FAILED.fetch_add(1, Relaxed);
            let first: String = e.chars().take(200).collect();
            eprintln!(
                "query pushdown shadow: {}: the pushed query failed: {first}",
                def.name
            );
        }
    }
}

fn row_id(v: &Value) -> String {
    match v {
        Value::Map(m) => match m.get("id") {
            Some(Value::Text(t)) => t.clone(),
            _ => "?".into(),
        },
        _ => "?".into(),
    }
}

/// What differs between two answers, by position and id only.
fn difference(a: &(Vec<Value>, usize), b: &(Vec<Value>, usize)) -> Option<String> {
    if a.1 != b.1 {
        return Some(format!("total {} against {}", a.1, b.1));
    }
    let n = a.0.len().max(b.0.len());
    for i in 0..n {
        match (a.0.get(i), b.0.get(i)) {
            (Some(x), Some(y)) if x == y => {}
            (x, y) => {
                // `{:?}`: a stored id with a line break cannot forge a log line.
                return Some(format!(
                    "row {i}: id {:?} against {:?}",
                    x.map_or_else(|| "none".into(), row_id),
                    y.map_or_else(|| "none".into(), row_id)
                ));
            }
        }
    }
    None
}

/// Deliberate mistakes of the lowering and the rule compiler, for `pushdown_mutants_are_caught`
/// (the emitter has its own, `obop_storage::pg_sql::Mutant`). Only a test turns one on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cmd {
    /// The own field grants whenever it is set, whoever it names.
    OwnIgnoresActor,
    /// The read group of a parent's model is not checked.
    ViaIgnoresReadGroup,
    /// Five parents instead of four.
    FiveHops,
    /// The see_all groups are ignored.
    SeeAllIgnored,
    /// A select sorts by its text instead of its option position.
    SelectOrderByText,
}

/// Whether the mistake `m` is planted: never outside tests.
#[cfg(test)]
pub(crate) fn mutant(m: Cmd) -> bool {
    mutants::is(m)
}

#[cfg(not(test))]
pub(crate) fn mutant(_: Cmd) -> bool {
    false
}

/// The order keys as the planted mistake changes them; outside tests, as they are.
pub(crate) fn mutate_order(keys: &mut [obop_storage::spec::OrderKey]) {
    use obop_storage::spec::{Col, OrderCol, Slot};
    if !mutant(Cmd::SelectOrderByText) {
        return;
    }
    for k in keys {
        if let OrderCol::Col(Col::SelPos { field, .. }) = &k.col {
            k.col = OrderCol::Col(Col::Field {
                slot: Slot::Str,
                field: field.clone(),
            });
        }
    }
}

/// The strategy of the last call on this thread, for the coverage guard of the tests.
#[cfg(test)]
pub(crate) mod trace {
    thread_local! {
        pub(crate) static LAST: std::cell::Cell<Option<super::Strategy>> = const { std::cell::Cell::new(None) };
    }
}

/// The switch of [`forced_oracle`], per thread.
#[cfg(test)]
pub(crate) mod force {
    thread_local! {
        pub(crate) static ORACLE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
}

#[cfg(test)]
pub(crate) mod mutants {
    pub(crate) use super::Cmd;
    use std::cell::Cell;

    pub(crate) const ALL: [Cmd; 5] = [
        Cmd::OwnIgnoresActor,
        Cmd::ViaIgnoresReadGroup,
        Cmd::FiveHops,
        Cmd::SeeAllIgnored,
        Cmd::SelectOrderByText,
    ];

    thread_local! {
        static ON: Cell<Option<Cmd>> = const { Cell::new(None) };
    }

    pub(crate) fn set(m: Option<Cmd>) {
        ON.with(|c| c.set(m));
    }

    pub(crate) fn is(m: Cmd) -> bool {
        ON.with(|c| c.get()) == Some(m)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_is_off_unless_it_says_on_or_shadow() {
        assert_eq!(Mode::parse(None), Ok(Mode::Off));
        assert_eq!(Mode::parse(Some("")), Ok(Mode::Off));
        assert_eq!(Mode::parse(Some(" On ")), Ok(Mode::On));
        assert_eq!(Mode::parse(Some("SHADOW")), Ok(Mode::Shadow));
        assert_eq!(Mode::parse(Some("off")), Ok(Mode::Off));
        for bad in ["1", "yes", "true", "o n"] {
            assert!(Mode::parse(Some(bad)).is_err(), "{bad}");
        }
        let s = Settings::new();
        assert_eq!(s.mode(), Mode::Off);
        assert_eq!(
            s.text_rules(),
            TextRules::Database(CollName::database_default())
        );
        assert_eq!(s.candidate_cap(), Some(DEFAULT_CANDIDATE_CAP));
        s.set_candidate_cap(0);
        assert_eq!(s.candidate_cap(), None);
        assert!(!s.strict());
    }

    #[test]
    fn the_text_rules_are_the_database_default_unless_named() {
        let db = |n: &str| Ok(TextRules::Database(CollName::new(n).unwrap()));
        assert_eq!(TextRules::parse(None), db("default"));
        assert_eq!(TextRules::parse(Some(" ")), db("default"));
        assert_eq!(TextRules::parse(Some("default")), db("default"));
        assert_eq!(TextRules::parse(Some("DEFAULT")), db("default"));
        assert_eq!(TextRules::parse(Some(" Default ")), db("default"));
        assert_eq!(TextRules::parse(Some("en_US.utf8")), db("en_US.utf8"));
        assert_eq!(TextRules::parse(Some(" und-x-icu ")), db("und-x-icu"));
        assert_eq!(TextRules::parse(Some("OBOP")), Ok(TextRules::Obop));
        for bad in ["a b", "x\"y", "é", "a;b"] {
            assert!(TextRules::parse(Some(bad)).is_err(), "{bad}");
        }
        assert_eq!(TextRules::Obop.collation(), None);
    }

    #[test]
    fn shadow_sampling_takes_the_given_share() {
        let s = Settings::new();
        s.set_shadow_percent(25);
        let taken = (0..400).filter(|_| s.sample()).count();
        assert_eq!(taken, 100);
        s.set_shadow_percent(0);
        assert!((0..100).all(|_| !s.sample()));
    }

    #[test]
    fn the_probe_has_one_order_per_tag_and_the_languages_differ() {
        let p = probe();
        assert_eq!(p.expected.len(), CollTag::ALL.len());
        for (_, v) in &p.expected {
            assert_eq!(v.len(), PROBE.len(), "the probe strings are distinct");
        }
        let of = |t: CollTag| &p.expected.iter().find(|(x, _)| *x == t).unwrap().1;
        // Swedish puts ä after z; German puts it with a.
        let pos = |v: &Vec<String>, s: &str| v.iter().position(|x| x == s).unwrap();
        assert!(pos(of(CollTag::Sv), "ä") > pos(of(CollTag::Sv), "z"));
        assert!(pos(of(CollTag::De), "ä") < pos(of(CollTag::De), "b"));
        // Digit runs compare as numbers.
        let und = of(CollTag::Und);
        assert!(pos(und, "item 2") < pos(und, "item 10"));
    }

    #[test]
    fn differences_name_the_position_and_the_id_and_no_value() {
        let row = |id: &str, secret: &str| {
            Value::map([("id", Value::text(id)), ("salary", Value::text(secret))])
        };
        let a = (vec![row("a", "100"), row("b", "200")], 2);
        assert_eq!(difference(&a, &a.clone()), None);
        let b = (vec![row("a", "100"), row("c", "300")], 2);
        let d = difference(&a, &b).unwrap();
        assert_eq!(d, "row 1: id \"b\" against \"c\"");
        assert!(!d.contains("200") && !d.contains("300"));
        let c = (vec![row("a", "999")], 1);
        assert_eq!(difference(&a, &c).unwrap(), "total 2 against 1");
    }
}
