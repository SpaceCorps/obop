//! The model engine (D56 to D58): the part of the command layer that knows what a model's rules
//! mean. Generated create, update, delete and action handlers call into it, so every surface
//! (REST, MCP, CLI) gets the same behaviour.
//!
//! - `unit`: a unit of work. Reads see the writes made so far; `commit` applies all of them in
//!   one storage transaction, or none.
//! - `computed`: computed fields, evaluated on read.
//! - `access`: row-level visibility.
//! - `seq`: sequence numbers, counters and uniqueness.
//! - `effects`: running an action: assertions, the transition, sequences and effects.
//! - `crud`: the generated create, update and delete, built from the above.
//! - `implied`: the actions an update of a governed field implies, in the unit of the update.

pub(crate) mod access;
pub(crate) mod bulk;
pub(crate) mod computed;
pub(crate) mod crud;
pub(crate) mod effects;
pub(crate) mod follow;
pub(crate) mod frozen;
pub(crate) mod hints;
pub(crate) mod implied;
pub(crate) mod model_rules;
pub(crate) mod paths;
pub(crate) mod replay;
pub(crate) mod seq;
pub(crate) mod unit;
pub(crate) mod upsert;

use crate::{ModelMeta, Store};
pub use obop_command_api::Actor;
use obop_registry::ModelDef;
use obop_storage::Fields;
use obop_values::Zones;
use serde_json::Value as J;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};

pub(crate) type Models = Arc<RwLock<HashMap<String, ModelMeta>>>;

/// Seconds since the Unix epoch. Replaceable so tests can cross a year end.
pub type ClockFn = Arc<dyn Fn() -> i64 + Send + Sync>;

pub(crate) fn system_clock() -> ClockFn {
    Arc::new(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64)
    })
}

/// The time zone settings of the instance (D72): the database and the platform zone.
pub(crate) type SharedZones = Arc<RwLock<Arc<Zones>>>;

/// The clock in microseconds since the epoch: the system time, or whole seconds of the clock a
/// test set (`replaced`). The one reading of `Engine::now_micros` and of the instant the
/// dispatcher stamps into a call (D88 Decision 7), so the two cannot differ.
pub(crate) fn micros_of(now: impl Fn() -> i64, replaced: bool) -> i64 {
    if replaced {
        return now().saturating_mul(1_000_000);
    }
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_micros() as i64)
}

/// Everything the generated handlers share.
#[derive(Clone)]
pub(crate) struct Engine {
    pub store: Store,
    pub models: Models,
    pub clock: Arc<RwLock<ClockFn>>,
    pub zones: SharedZones,
    /// Set when a test replaced the clock: `$now` is then whole seconds of that clock, not the
    /// system time down to the microsecond.
    pub clock_replaced: Arc<AtomicBool>,
    /// The instance currency, for the default `$instance.currency` (D95).
    pub currency: Arc<RwLock<String>>,
    /// The query pushdown of D76.
    pub pushdown: Arc<crate::pushdown::Settings>,
}

impl Engine {
    pub fn def(&self, name: &str) -> Option<Arc<ModelDef>> {
        self.models.read().unwrap().get(name).map(|m| m.def.clone())
    }

    /// Whether the generated `create` and `update` are bound for `name` (see
    /// `ModelMeta::generated_writes`).
    pub fn has_generated_writes(&self, name: &str) -> bool {
        self.models
            .read()
            .unwrap()
            .get(name)
            .is_some_and(|m| m.generated_writes)
    }

    /// Whether an action effect may write `name`: it has the generated writes and its module has
    /// not refused effects (`Dispatcher::refuse_effects`).
    pub fn effects_may_write(&self, name: &str) -> bool {
        self.models
            .read()
            .unwrap()
            .get(name)
            .is_some_and(|m| m.generated_writes && !m.effects_refused)
    }

    pub fn now(&self) -> i64 {
        (self.clock.read().unwrap())()
    }

    /// The current time in microseconds since the epoch.
    pub fn now_micros(&self) -> i64 {
        micros_of(|| self.now(), self.clock_replaced.load(Ordering::Relaxed))
    }

    pub fn zones(&self) -> Arc<Zones> {
        self.zones.read().unwrap().clone()
    }

    /// The instance currency (D95 `$instance.currency`): what the operator set
    /// (`OBOP_CURRENCY`), else the `currency` of the instance settings, else EUR. The settings
    /// are read through the unit of work of the caller.
    pub(crate) fn currency_in(&self, reads: &dyn unit::Reads) -> String {
        currency_of(&self.currency.read().unwrap(), || {
            reads.get("obop_setting", "instance").ok().flatten()
        })
    }

    pub fn backend(&self) -> &dyn obop_storage::Backend {
        &*self.store.backend
    }

    /// A unit of work over this engine's backend, with the usual cap on the records it may touch.
    ///
    /// Every handler starts its unit here and not with `Unit::new(eng.backend())`, so what a unit
    /// needs to know about the call it serves (who writes, which rules guard the records) is
    /// added in this one place later and no handler changes (K18).
    /// It checks the immutability guards of D77 before every write.
    pub fn unit(&self) -> unit::Unit<'_> {
        self.ready(unit::Unit::new(self.backend()))
    }

    /// As `unit`, with another cap on the records the unit may touch (bulk work).
    pub fn unit_with_cap(&self, cap: usize) -> unit::Unit<'_> {
        self.ready(unit::Unit::with_cap(self.backend(), cap))
    }

    /// As `unit`, with no cap (sequence and counter work that is bounded by its own rules).
    pub fn unit_unbounded(&self) -> unit::Unit<'_> {
        self.ready(unit::Unit::unbounded(self.backend()))
    }

    /// What every unit of this engine knows: the guards of D77 and the platform zone of D72.
    fn ready<'a>(&'a self, unit: unit::Unit<'a>) -> unit::Unit<'a> {
        unit.guarded(self.def_look())
            .following(self.kept_look())
            .in_zones(self.zones())
    }

    /// The readonly copies that follow a field of the model asked about (D123).
    fn kept_look(&self) -> unit::KeptLook<'_> {
        Box::new(move |source: &str| {
            let models = self.models.read().unwrap();
            let look = |n: &str| models.get(n).map(|m| m.def.clone());
            models
                .values()
                .flat_map(|m| follow::copies_of(&m.def, &look))
                .filter(|k| k.target == source)
                .collect()
        })
    }

    fn def_look(&self) -> unit::DefLook<'_> {
        Box::new(move |n: &str| self.def(n))
    }
}

// ---- time ----------------------------------------------------------------------------------

/// Calendar parts of a Unix time in UTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Civil {
    pub year: i64,
    pub month: i64,
    pub day: i64,
    pub hour: i64,
    pub minute: i64,
    pub second: i64,
}

pub fn civil(secs: i64) -> Civil {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Days since 1970-01-01 to a proleptic Gregorian date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    Civil {
        year,
        month,
        day,
        hour: rem / 3600,
        minute: rem % 3600 / 60,
        second: rem % 60,
    }
}

impl Civil {
    pub fn date(&self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
    pub fn rfc3339(&self) -> String {
        format!(
            "{}T{:02}:{:02}:{:02}Z",
            self.date(),
            self.hour,
            self.minute,
            self.second
        )
    }
}

/// The one instance currency (D95): `set` (the operator's variable, empty when unset), else the
/// `currency` of the instance settings when it is a code obop accepts, else
/// [`crate::DEFAULT_CURRENCY`]. The setting is what an administrator chooses in Customize.
pub(crate) fn currency_of(set: &str, setting: impl FnOnce() -> Option<Fields>) -> String {
    if !set.is_empty() {
        return set.to_string();
    }
    let chosen = || {
        let row = setting()?;
        let doc: J = serde_json::from_str(row.get("value")?.as_str()?).ok()?;
        let code = doc.get("currency")?.as_str()?;
        obop_registry::limits::is_currency_code(code).then(|| code.to_string())
    };
    chosen().unwrap_or_else(|| crate::DEFAULT_CURRENCY.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_administrators_scoped_agent_holds_its_scopes_and_nothing_else() {
        use crate::{ADMIN_GROUP, Principal};
        let p = Principal::agent(
            "root/agent",
            &[ADMIN_GROUP],
            &["purchase.user", "inventory.user"],
        );
        let a = Actor::of(&p);
        assert!(!a.admin);
        assert!(a.holds("purchase.user") && a.holds("inventory.user"));
        assert!(!a.holds("purchase.manager"));
        // A person's agent still gets only the scopes the person holds.
        let p = Principal::agent(
            "ann/agent",
            &["purchase.user"],
            &["purchase.user", "hr.user"],
        );
        let a = Actor::of(&p);
        assert!(a.holds("purchase.user") && !a.holds("hr.user"));
        // An unscoped person keeps exactly the groups held.
        let a = Actor::of(&Principal::user("bo", &["sales.user"]));
        assert!(a.holds("sales.user") && !a.holds("purchase.user"));
    }

    #[test]
    fn civil_time_is_right_across_leap_days_and_year_ends() {
        assert_eq!(civil(0).date(), "1970-01-01");
        assert_eq!(civil(951_782_400).date(), "2000-02-29");
        assert_eq!(civil(1_709_164_800).date(), "2024-02-29");
        assert_eq!(civil(1_735_689_599).rfc3339(), "2024-12-31T23:59:59Z");
        assert_eq!(civil(1_735_689_600).date(), "2025-01-01");
        assert_eq!(civil(-1).rfc3339(), "1969-12-31T23:59:59Z");
    }

    /// The three constructors of a unit differ only in the cap on the records it may touch.
    #[test]
    fn the_unit_constructors_differ_only_in_their_cap() {
        use obop_registry::rules::MAX_EFFECT_RECORDS;
        let eng = crate::Dispatcher::new().engine(&Store::new());

        let mut u = eng.unit();
        u.spend(MAX_EFFECT_RECORDS).unwrap();
        assert!(u.spend(1).is_err());

        let mut u = eng.unit_with_cap(3);
        u.spend(3).unwrap();
        assert!(u.spend(1).is_err());

        let mut u = eng.unit_unbounded();
        u.spend(MAX_EFFECT_RECORDS * 10).unwrap();
    }

    /// An action that goes on in the unit of an update may write as many records as when it is
    /// called by itself: what the update wrote before it does not count against its budget.
    #[test]
    fn a_unit_that_goes_on_with_a_budget_of_its_own_counts_from_where_it_took_over() {
        use obop_registry::rules::MAX_EFFECT_RECORDS;
        let eng = crate::Dispatcher::new().engine(&Store::new());
        let held = |n: usize| {
            let mut u = eng.unit();
            u.spend(n).unwrap();
            u.hold()
        };
        // Carried as it is, the three writes count.
        let mut u = eng.unit().resume(held(3));
        u.spend(MAX_EFFECT_RECORDS - 3).unwrap();
        assert!(u.spend(1).is_err());
        // With a budget of its own, the cap is counted from the three.
        let mut u = eng.unit().resume(held(3)).own_budget();
        u.spend(MAX_EFFECT_RECORDS).unwrap();
        assert!(u.spend(1).is_err());
    }

    /// Every unit of work, in every handler, starts from the engine (`Engine::unit*`), and the
    /// engine is built in one place (`Dispatcher::engine`). A path that built its own would be a
    /// unit the next change to the constructor does not reach, in the one place where the request
    /// guard and the unit's rules have to be the same for every handler. The scan reads the source
    /// of this crate and ignores the test code (what follows `#[cfg(test)]`, and the files of
    /// tests).
    #[test]
    fn no_handler_builds_its_own_unit_or_engine() {
        use std::path::Path;

        fn sources(dir: &Path, out: &mut Vec<(String, String)>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    sources(&path, out);
                    continue;
                }
                let name = path.file_name().unwrap().to_string_lossy().to_string();
                if !name.ends_with(".rs") || name == "tests.rs" || name.ends_with("_tests.rs") {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                let live = text.split("#[cfg(test)]").next().unwrap().to_string();
                out.push((path.to_string_lossy().replace('\\', "/"), live));
            }
        }
        let mut files = Vec::new();
        sources(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut files,
        );
        assert!(files.len() > 20, "the scan found {} files", files.len());

        // What is built, how a line says so (the definitions `struct Engine {` and `impl Engine {`
        // are not constructions), and the only files that may say it.
        struct Rule {
            what: &'static str,
            says_so: fn(&str) -> bool,
            allowed: &'static [&'static str],
        }
        let rules = [
            Rule {
                what: "a unit",
                says_so: |l| {
                    ["Unit::new(", "Unit::with_cap(", "Unit::unbounded("]
                        .iter()
                        .any(|n| l.contains(n))
                },
                allowed: &["src/engine/mod.rs", "src/engine/unit.rs"],
            },
            Rule {
                what: "an engine",
                says_so: |l| {
                    let t = l.trim_start();
                    t.starts_with("Engine {") || t.contains("= Engine {") || t.contains("(Engine {")
                },
                allowed: &["src/store.rs"],
            },
        ];
        for Rule {
            what,
            says_so,
            allowed,
        } in rules
        {
            let mut seen_where_allowed = false;
            for (path, live) in &files {
                let hits = live
                    .lines()
                    .filter(|l| !l.trim_start().starts_with("//") && says_so(l))
                    .count();
                if allowed.iter().any(|a| path.ends_with(a)) {
                    seen_where_allowed |= hits > 0;
                } else {
                    assert_eq!(hits, 0, "{path} builds {what} of its own");
                }
            }
            assert!(
                seen_where_allowed,
                "nothing builds {what} where it should: the scan looks at the wrong thing"
            );
        }
    }
}
