//! Locale-aware text ordering for server-side sorts (D3).
//!
//! The back office sorts text in the browser with
//! `new Intl.Collator(locale, { numeric: true, sensitivity: "base" })` and falls back to comparing
//! the raw text. The server does the same with the Unicode Collation Algorithm and the CLDR
//! tailorings from `icu_collator` (Unicode-3.0 licence, data compiled in, no network and no system
//! locale): primary strength (letters only, so `a`, `A` and `á` tie), numeric ordering of digit
//! runs (`item 2` before `item 10`), then the raw text, then the record id, so the order is total and
//! stable. German, Swedish, Finnish and Polish therefore order `ä`, `å`, `ö` and `ł` as their
//! dictionaries do, and the same page sorts the same way on the server and in the browser. The
//! `lang` hint in the `search` input picks the tailoring (a BCP-47 tag such as `sv` or `de-AT`);
//! without it the root (language-neutral) order applies.
//!
//! Cost: comparing two strings is linear in their length; a sort is `O(n log n)` comparisons over
//! the matching records, and the collator is built once per query.
//!
//! These are obop's own text rules, the definition on memory and SQLite. On PostgreSQL with the
//! query pushdown on, text follows the database's text rules instead (D76 Decision 5): the order,
//! the ranges and `contains` of a collation of the database, which the instance names
//! (`OBOP_QUERY_COLLATION`). A pushed query has them in its SQL; an evaluation in memory on that
//! store ([`DbRules`]) asks the database for them ([`DbText`]), so every path gives the
//! database's answer.

use icu_collator::options::{CollatorOptions, Strength};
use icu_collator::preferences::CollationNumericOrdering;
use icu_collator::{Collator, CollatorBorrowed, CollatorPreferences};
use icu_locale::Locale;
use obop_storage::spec::CollName;
use obop_storage::{Backend, TextAnswer, TextAsk};
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};

/// An evaluation in memory that follows the database's text rules: the store that answers the
/// text questions, the collation, and the conditions the database has already checked (they are
/// exact there and are not evaluated again).
pub(crate) struct DbRules<'a> {
    pub(crate) backend: &'a dyn Backend,
    pub(crate) coll: CollName,
    /// By condition index: checked by the database.
    pub(crate) skip: Vec<bool>,
}

impl DbRules<'_> {
    /// The database's answers to `ask` in the instance's collation (nothing is asked when it is
    /// empty).
    pub(crate) fn ask(&self, ask: TextAsk) -> Result<TextAnswer, String> {
        self.ask_in(&self.coll, ask)
    }

    /// The database's answers to `ask` in `coll`: the instance's, or the one a typed text field
    /// declares (D104 Decision 5 (c)).
    pub(crate) fn ask_in(&self, coll: &CollName, mut ask: TextAsk) -> Result<TextAnswer, String> {
        if ask.rank.is_empty() && ask.contains.is_empty() {
            return Ok(TextAnswer::default());
        }
        ask.coll = Some(coll.clone());
        self.backend
            .text_answers(&ask)?
            .ok_or_else(|| "the store does not answer the questions of its text rules".to_string())
    }

    pub(crate) fn skips(&self, cond: usize) -> bool {
        self.skip.get(cond).copied().unwrap_or(false)
    }
}

/// What the database answered for the text of one evaluation: per collation the rank of each
/// string in its order, and per condition the strings that contain its needle. A field orders
/// and compares in the collation its typed column declares, else in the instance's.
#[derive(Debug)]
pub(crate) struct DbText {
    default: CollName,
    colls: BTreeMap<String, CollName>,
    rank: HashMap<CollName, HashMap<String, u64>>,
    contains: HashMap<usize, HashSet<String>>,
}

impl DbText {
    /// An evaluation with no answers yet: `default` is the instance's collation and `colls` the
    /// collation of each field that declares one.
    pub(crate) fn new(default: CollName, colls: BTreeMap<String, CollName>) -> DbText {
        DbText {
            default,
            colls,
            rank: HashMap::new(),
            contains: HashMap::new(),
        }
    }

    /// Add the answers to the questions `ask` put in `coll` (`conds` names the condition of each
    /// `contains` question).
    pub(crate) fn add(
        &mut self,
        coll: &CollName,
        ask: TextAsk,
        conds: &[usize],
        answer: TextAnswer,
    ) -> Result<(), String> {
        if answer.rank.len() != ask.rank.len() || answer.contains.len() != ask.contains.len() {
            return Err("the database answered another number of text questions".into());
        }
        self.rank
            .entry(coll.clone())
            .or_default()
            .extend(ask.rank.into_iter().zip(answer.rank));
        for ((i, (_, hay)), hits) in conds.iter().zip(ask.contains).zip(answer.contains) {
            if hits.len() != hay.len() {
                return Err("the database answered another number of text questions".into());
            }
            let set: HashSet<String> = hay
                .into_iter()
                .zip(hits)
                .filter_map(|(s, hit)| hit.then_some(s))
                .collect();
            self.contains.insert(*i, set);
        }
        Ok(())
    }

    /// The order of two texts of `field` in its collation. Every string of the evaluation was
    /// ranked; a string that was not (a bug) sorts by its bytes after the ranked ones.
    pub(crate) fn compare(&self, field: &str, a: &str, b: &str) -> Ordering {
        let coll = self.colls.get(field).unwrap_or(&self.default);
        let ranks = self.rank.get(coll);
        match (ranks.and_then(|r| r.get(a)), ranks.and_then(|r| r.get(b))) {
            (Some(x), Some(y)) => x.cmp(y),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => a.cmp(b),
        }
    }

    /// Does `hay` contain the needle of condition `cond`, as the database's `ILIKE` says?
    pub(crate) fn contains(&self, cond: usize, hay: &str) -> bool {
        self.contains.get(&cond).is_some_and(|s| s.contains(hay))
    }
}

/// Longest accepted `lang` hint.
const MAX_LANG: usize = 35;

pub struct TextOrder {
    collator: CollatorBorrowed<'static>,
}

impl std::fmt::Debug for TextOrder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TextOrder")
    }
}

/// Check a `lang` hint; the error names the problem.
pub fn parse_lang(lang: &str) -> Result<Locale, String> {
    let bad = || "lang must be a BCP-47 language tag such as \"sv\" or \"de-AT\"".to_string();
    if lang.is_empty() || lang.len() > MAX_LANG {
        return Err(bad());
    }
    lang.parse::<Locale>().map_err(|_| bad())
}

impl TextOrder {
    /// The order of `lang`, or the root order when `None`.
    pub fn new(lang: Option<&Locale>) -> Self {
        let mut prefs = lang.map_or_else(CollatorPreferences::default, CollatorPreferences::from);
        prefs.numeric_ordering = Some(CollationNumericOrdering::True);
        let mut options = CollatorOptions::default();
        options.strength = Some(Strength::Primary);
        let collator = Collator::try_new(prefs, options)
            .or_else(|_| Collator::try_new(CollatorPreferences::default(), options))
            .expect("the root collation data is compiled in");
        TextOrder { collator }
    }

    /// Collation order, then the exact text. `Equal` only for identical strings.
    pub fn compare(&self, a: &str, b: &str) -> Ordering {
        self.collator.compare(a, b).then_with(|| a.cmp(b))
    }
}
