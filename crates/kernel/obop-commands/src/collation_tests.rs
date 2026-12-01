//! The text order of the database's collations against `collate::TextOrder` (icu4x), the order
//! of the in-memory evaluator (D76 Decision 11), on a real PostgreSQL server.
//!
//! `collation_random_corpus_matches_icu4x` is the named acceptance test: eight tags, ascending and
//! descending, 5,000 random strings each (`OBOP_COLLATION_PER_TAG`) over scripts whose order has
//! been stable across ICU and CLDR releases, Han excluded (AD-1), and no difference allowed.
//!
//! `collation_measure_server_icu` is ignored: it measures, for owner question Q48, what differs
//! on the server at hand. It prints the server's ICU, whether the probe passes for each tag, the
//! random corpus per script class (including the classes the test excludes), the relative
//! position of every single code point in the root order (the count outside the longest common
//! subsequence, by general category and for Han), and every code point whose `lower()` differs
//! from Rust's `to_lowercase()`. Run it with `--ignored --nocapture` against each server.

use crate::Store;
use crate::collate::TextOrder;
use crate::keyexpr_parity::Rng;
use crate::pushdown;
use icu_properties::CodePointMapData;
use icu_properties::props::{GeneralCategory, Script};
use obop_storage::spec::CollTag;
use obop_storage::testing::TestDb;
use postgres::{Client, NoTls};
use std::collections::BTreeMap;

struct Server {
    _db: TestDb,
    _store: Store,
    c: Client,
    caps: obop_storage::spec::QueryCaps,
}

fn server() -> Option<Server> {
    let db = TestDb::new()?;
    let store = Store::open(db.url()).unwrap();
    let caps = store
        .backend
        .ensure_query_support(pushdown::probe())
        .unwrap();
    if !caps.lower {
        eprintln!("skipped: the server has no ICU");
        return None;
    }
    let c = Client::connect(db.url(), NoTls).unwrap();
    Some(Server {
        _db: db,
        _store: store,
        c,
        caps,
    })
}

fn order_of(tag: CollTag) -> TextOrder {
    let locale = match tag {
        CollTag::Und => None,
        t => t.tag().parse::<icu_locale::Locale>().ok(),
    };
    TextOrder::new(locale.as_ref())
}

fn server_sorted(c: &mut Client, tag: CollTag, strings: &[String], desc: bool) -> Vec<String> {
    let sql = format!(
        "SELECT s FROM unnest($1::text[]) AS t(s) ORDER BY s COLLATE {} {}",
        tag.collation(),
        if desc { "DESC" } else { "ASC" }
    );
    c.query(&sql, &[&strings])
        .unwrap()
        .iter()
        .map(|r| r.get(0))
        .collect()
}

fn ours_sorted(tag: CollTag, strings: &[String], desc: bool) -> Vec<String> {
    let order = order_of(tag);
    let mut v = strings.to_vec();
    v.sort_by(|a, b| order.compare(a, b));
    if desc {
        v.reverse();
    }
    v
}

/// The characters of a script class, and whether its order is stable enough to assert.
fn class(name: &str) -> (Vec<char>, bool) {
    let range = |a: u32, b: u32| (a..=b).filter_map(char::from_u32).collect::<Vec<char>>();
    let mut v: Vec<char> = Vec::new();
    let stable = match name {
        "latin" => {
            v.extend(('a'..='z').chain('A'..='Z'));
            v.extend(
                range(0xC0, 0x17F)
                    .into_iter()
                    .filter(|c| !matches!(*c, '×' | '÷')),
            );
            v.extend("0123456789 .,-_'/()&+".chars());
            v.extend(['\u{a0}', '\u{301}', '\u{308}', '\u{30a}']);
            true
        }
        "greek_cyrillic_hebrew" => {
            v.extend(range(0x391, 0x3A9));
            v.extend(range(0x3B1, 0x3C9));
            v.extend(range(0x410, 0x44F));
            v.extend(range(0x5D0, 0x5EA));
            v.extend("0123456789 -".chars());
            true
        }
        "digits_fullwidth" => {
            v.extend(range(0xFF10, 0xFF19));
            v.extend("0123456789 ax".chars());
            true
        }
        "arabic_devanagari_thai" => {
            v.extend(range(0x621, 0x64A));
            v.extend(range(0x905, 0x939));
            v.extend(range(0xE01, 0xE30));
            false
        }
        "hangul" => {
            v.extend(range(0xAC00, 0xAC00 + 400));
            false
        }
        "emoji_symbols" => {
            v.extend(range(0x1F300, 0x1F64F));
            v.extend(range(0x2190, 0x21FF));
            v.extend(range(0x2600, 0x26FF));
            false
        }
        "ignorable_controls" => {
            v.extend(range(0x1, 0x1F));
            v.extend(['\u{200b}', '\u{200c}', '\u{200d}', '\u{feff}', '\u{ad}']);
            v.extend("ab".chars());
            false
        }
        "han" => {
            v.extend(range(0x4E00, 0x4E00 + 600));
            v.extend(range(0x20000, 0x20000 + 100));
            false
        }
        _ => unreachable!(),
    };
    (v, stable)
}

const CLASSES: [&str; 8] = [
    "latin",
    "greek_cyrillic_hebrew",
    "digits_fullwidth",
    "arabic_devanagari_thai",
    "hangul",
    "emoji_symbols",
    "ignorable_controls",
    "han",
];

fn corpus(r: &mut Rng, chars: &[char], n: usize) -> Vec<String> {
    (0..n)
        .map(|_| {
            let len = r.below(13);
            let mut s: String = (0..len).map(|_| *r.pick(chars)).collect();
            if r.chance(10) {
                s.push_str(&(r.below(200)).to_string());
            }
            s
        })
        .collect()
}

/// Positions where two orders of the same strings differ: `(index, server, ours)`.
fn first_difference(a: &[String], b: &[String]) -> Option<(usize, String, String)> {
    a.iter()
        .zip(b)
        .enumerate()
        .find(|(_, (x, y))| x != y)
        .map(|(i, (x, y))| (i, x.clone(), y.clone()))
}

fn per_tag() -> usize {
    std::env::var("OBOP_COLLATION_PER_TAG")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(5000)
}

#[test]
fn collation_random_corpus_matches_icu4x() {
    let Some(mut s) = server() else { return };
    assert_eq!(
        s.caps.collations,
        CollTag::ALL.to_vec(),
        "the probe fails on this server for {:?}",
        s.caps.collations_failed
    );
    let n = per_tag();
    let mut r = Rng(0x0D76_C011);
    let mut failures = Vec::new();
    let mut compared = 0;
    for tag in CollTag::ALL {
        let mut strings = Vec::new();
        for name in CLASSES {
            let (chars, stable) = class(name);
            if stable {
                strings.extend(corpus(&mut r, &chars, n / 3 + 1));
            }
        }
        strings.truncate(n);
        for desc in [false, true] {
            let theirs = server_sorted(&mut s.c, tag, &strings, desc);
            let ours = ours_sorted(tag, &strings, desc);
            compared += theirs.len();
            if let Some((i, a, b)) = first_difference(&theirs, &ours) {
                failures.push(format!(
                    "{} {}: position {i}: server {a:?}, icu4x {b:?}",
                    tag.tag(),
                    if desc { "desc" } else { "asc" }
                ));
            }
        }
    }
    eprintln!("collation_random_corpus_matches_icu4x: {compared} positions compared");
    assert!(failures.is_empty(), "{failures:#?}");
}

/// The indices of `ranks` that lie outside one longest increasing subsequence.
fn outside_lis(ranks: &[usize]) -> Vec<usize> {
    let mut tails: Vec<usize> = Vec::new();
    let mut prev = vec![usize::MAX; ranks.len()];
    for (i, &x) in ranks.iter().enumerate() {
        let k = tails.partition_point(|&j| ranks[j] < x);
        if k > 0 {
            prev[i] = tails[k - 1];
        }
        if k == tails.len() {
            tails.push(i);
        } else {
            tails[k] = i;
        }
    }
    let mut keep = vec![false; ranks.len()];
    let mut at = tails.last().copied().unwrap_or(usize::MAX);
    while at != usize::MAX {
        keep[at] = true;
        at = prev[at];
    }
    (0..ranks.len()).filter(|i| !keep[*i]).collect()
}

fn category(c: char) -> String {
    let gc = CodePointMapData::<GeneralCategory>::new().get(c);
    format!("{gc:?}")
}

fn is_han(c: char) -> bool {
    CodePointMapData::<Script>::new().get(c) == Script::Han
}

#[test]
#[ignore = "a measurement for Q48: run with --ignored --nocapture against each server"]
fn collation_measure_server_icu() {
    let Some(mut s) = server() else { return };
    let row =
        s.c.query_one(
            "SELECT version(), icu_unicode_version(), (SELECT collversion FROM pg_collation \
             WHERE collname = 'und-x-icu')",
            &[],
        )
        .unwrap();
    let version: String = row.get(0);
    let unicode: Option<String> = row.get(1);
    let collversion: Option<String> = row.get(2);
    println!("server: {version}");
    println!("ICU Unicode version: {unicode:?}; und-x-icu collation version: {collversion:?}");
    println!(
        "probe: passes for {:?}; fails for {:?}",
        s.caps.collations, s.caps.collations_failed
    );
    // The random corpus per class and tag.
    let n = per_tag();
    for name in CLASSES {
        let (chars, stable) = class(name);
        let mut r = Rng(0x0D76_C012);
        let strings = corpus(&mut r, &chars, n);
        let mut differ = Vec::new();
        for tag in CollTag::ALL {
            for desc in [false, true] {
                let theirs = server_sorted(&mut s.c, tag, &strings, desc);
                let ours = ours_sorted(tag, &strings, desc);
                let wrong = theirs.iter().zip(&ours).filter(|(a, b)| a != b).count();
                if wrong > 0 {
                    differ.push(format!(
                        "{}{}: {wrong}",
                        tag.tag(),
                        if desc { " desc" } else { "" }
                    ));
                }
            }
        }
        println!(
            "random corpus {name} ({}; {n} strings, 8 tags, both directions): {}",
            if stable {
                "asserted in CI"
            } else {
                "not asserted"
            },
            if differ.is_empty() {
                "0 positions differ".to_string()
            } else {
                format!("positions that differ: {}", differ.join(", "))
            }
        );
    }
    // Every single code point but NUL and the surrogates, in the root order.
    let all: Vec<String> = (1u32..=0x10FFFF)
        .filter_map(char::from_u32)
        .map(String::from)
        .collect();
    let theirs = server_sorted(&mut s.c, CollTag::Und, &all, false);
    let ours = ours_sorted(CollTag::Und, &all, false);
    let rank: std::collections::HashMap<&str, usize> = ours
        .iter()
        .enumerate()
        .map(|(i, s)| (s.as_str(), i))
        .collect();
    let ranks: Vec<usize> = theirs.iter().map(|s| rank[s.as_str()]).collect();
    let out = outside_lis(&ranks);
    let mut by_cat: BTreeMap<String, usize> = BTreeMap::new();
    let mut han = 0;
    let mut sample: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for i in &out {
        let c = theirs[*i].chars().next().unwrap();
        if is_han(c) {
            han += 1;
            continue;
        }
        let cat = category(c);
        *by_cat.entry(cat.clone()).or_default() += 1;
        let e = sample.entry(cat).or_default();
        if e.len() < 12 {
            e.push(format!("U+{:04X}", c as u32));
        }
    }
    println!(
        "single code points: {} compared, {} in a different relative position: {han} Han, other by icu4x general category: {by_cat:?}",
        all.len(),
        out.len()
    );
    println!("  samples: {sample:?}");
    // Of those, the ones the server's own ICU knows (printable under an ICU collation: an
    // unassigned code point is not), which are differences of the collation data rather than of
    // the Unicode version.
    let printable: Vec<bool> = s
        .c
        .query(
            "SELECT (s COLLATE \"und-x-icu\") ~ '^[[:print:]]$' FROM unnest($1::text[])              WITH ORDINALITY AS t(s, i) ORDER BY i",
            &[&theirs],
        )
        .unwrap()
        .iter()
        .map(|r| r.get(0))
        .collect();
    let mut known: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut known_han = 0;
    for i in &out {
        if !printable[*i] {
            continue;
        }
        let c = theirs[*i].chars().next().unwrap();
        if is_han(c) {
            known_han += 1;
            continue;
        }
        known
            .entry(category(c))
            .or_default()
            .push(format!("U+{:04X}", c as u32));
    }
    let n: usize = known.values().map(Vec::len).sum();
    println!("  of which the server's ICU assigns: {known_han} Han and {n} other, by category:");
    for (cat, cps) in &known {
        let shown: Vec<&String> = cps.iter().take(40).collect();
        println!(
            "    {cat} {}: {shown:?}{}",
            cps.len(),
            if cps.len() > 40 { " ..." } else { "" }
        );
    }
    // lower() against Rust.
    let rows =
        s.c.query(
            "SELECT s, lower(s COLLATE \"und-x-icu\") FROM unnest($1::text[]) AS t(s)",
            &[&all],
        )
        .unwrap();
    let mut lower: Vec<String> = Vec::new();
    for r in &rows {
        let x: String = r.get(0);
        let l: String = r.get(1);
        if l != x.to_lowercase() {
            let c = x.chars().next().unwrap();
            lower.push(format!(
                "U+{:04X} ({}): server {:?}, Rust {:?}",
                c as u32,
                category(c),
                l,
                x.to_lowercase()
            ));
        }
    }
    println!(
        "lower() differs from to_lowercase() on {} code points:",
        lower.len()
    );
    for l in &lower {
        println!("  {l}");
    }
}
