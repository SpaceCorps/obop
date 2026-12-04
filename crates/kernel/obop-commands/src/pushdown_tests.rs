//! The query pushdown of D76 against the in-memory evaluator, the oracle, on a real PostgreSQL
//! server.
//!
//! One scratch database per test holds three models with every row rule of D58 that this package
//! compiles (`own`, a stored `public_field`, `shared_with`, `see_all`, `via`, and a chain of
//! parents longer than the hop limit), every field kind that a query can filter or sort, and a
//! computed field. The stored values are hostile on purpose: the generators of the key
//! expression parity test (`keyexpr_parity`) supply impossible dates, floats where integers
//! belong, huge numbers, wrong JSON types and separators that are not separators, and a share of
//! each field is missing or of the wrong type. Text that is sorted avoids Han, emoji and code
//! points that the server's ICU may not assign (the accepted differences AD-1 and AD-2 of D76).
//!
//! The differential test sends every generated query twice through the dispatcher, with the
//! switch off (the oracle) and on (with `OBOP_QUERY_STRICT`, so a data exception or a gate that
//! disagrees is an error), and the answers must be equal: rows, order, total, groups and error
//! messages. A difference is shrunk (conditions, order keys, paging and the language are dropped
//! while it persists) and reported with the seed. Nine kinds of principal run, 1,500 queries each
//! (`OBOP_PUSHDOWN_PER_PRINCIPAL`; the acceptance run of Q50 is 10,000), from the seed
//! `OBOP_PUSHDOWN_SEED`.
//!
//! The tests run when `OBOP_TEST_POSTGRES_URL` is set; the kill switch is also checked on the
//! memory backend.

mod aggregate;
mod joins;

use crate::keyexpr_parity::{
    Rng, gen_date, gen_decimal, gen_instant, gen_members, gen_number, gen_other,
};
use crate::pushdown::{self, Mode, Strategy, TextRules, mutants::Cmd};
use crate::{ADMIN_GROUP, Dispatcher, Principal, Store, Surface, Value, Vault};
use obop_registry::{Access, FieldDef as F, FieldKind, ModelDef, Module, intern};
use obop_storage::CollationProbe;
use obop_storage::Op;
use obop_storage::pg_sql::Mutant;
use obop_storage::spec::CollName;
use obop_types::DataClass;
use serde_json::Value as J;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

const U: &str = "pd.user";
const MGR: &str = "pd.manager";
const PROJ: &str = "pd.project";

/// Select options whose order by position differs from their order as text.
const OPTS: [&str; 6] = ["open", "in progress", "done", "ünï", "a,b", "Zed"];

/// Names of people: the principals, near misses (case, a substring, a padded name) and the LIKE
/// specials.
const PEOPLE: [&str; 12] = [
    "ann",
    "Ann",
    "joann",
    "anna",
    "bob",
    "mia",
    "100%",
    "o'brien",
    "x_y",
    "",
    "ann\u{a0}",
    "Åsa",
];

/// Words that tie, differ only in case or marks, or order differently by language and as numbers.
const WORDS: [&str; 26] = [
    "apple",
    "Apple",
    "äpple",
    "Äpple",
    "apples",
    "zebra",
    "Zebra",
    "item 2",
    "item 10",
    "Item 1",
    "a b",
    "ab",
    "a-b",
    "",
    " ",
    "ç",
    "ø",
    "ll",
    "ch",
    "100%",
    "x_y",
    "a\\b",
    "Ωmega",
    "дом",
    "ångström",
    "Øre",
];

/// Characters of generated text that is sorted: the hostile alphabet of the parity test without
/// Han, emoji and the last scalar value.
const SAFE: &[char] = &[
    'a', 'b', 'z', 'A', 'Z', '0', '1', '9', ' ', ',', ';', '.', '-', '_', '%', '\\', '\'', '"',
    '/', '|', '\t', '\n', '\u{a0}', '\u{2003}', 'é', 'ñ', 'ü', 'ß', 'Å', 'ø', 'Ł', 'ç', 'Σ', 'σ',
    'ς', 'Α', 'Ω', 'Д', 'д', 'Я', 'İ', 'ı', 'I', 'i', '\u{301}', '\u{308}', 'ש', '０', '９',
    '\u{1}', '\u{7f}', 'ä', 'ö', 'å', 'æ', 'ł', 'ś', 'ż', 'č',
];

const DATES: [&str; 10] = [
    "2024-02-29",
    "2024-03-01",
    "2025-12-31",
    "2026-01-01",
    "2026-04-01",
    "2026-04-15",
    "1999-12-31",
    "0001-01-01",
    "9999-12-31",
    "2026-04-01",
];

const INSTANTS: [&str; 8] = [
    "2026-04-01T08:00:00.000000Z",
    "2026-04-01T08:00:00.000001Z",
    "2026-03-31T23:59:59.999999Z",
    "1970-01-01T00:00:00.000000Z",
    "0001-01-01T00:00:00.000000Z",
    "9999-12-31T23:59:59.999999Z",
    "2024-02-29T12:00:00.000000Z",
    "2026-04-01T08:00:00.000000Z",
];

const DECS: [&str; 9] = [
    "1.5",
    "1.50",
    "-0.0001",
    "0",
    "2",
    "12345678901234.1234",
    "-3.25",
    "100",
    "0.0000",
];

fn f(name: &'static str) -> F {
    F::new(name, "d", DataClass::None, false, U)
}

fn model(p: &str, name: &str, group: &'static str, fields: Vec<F>, access: Access) -> ModelDef {
    ModelDef {
        name: intern(&format!("{p}_{name}")),
        description: "d",
        read_group: group,
        write_group: group,
        access: Some(access),
        fields,
        commands: vec![],
        ext: Default::default(),
    }
}

/// The levels of the chain of parents: one more than the hop limit of the gate.
const LEVELS: usize = 6;

/// A project (own, public, shared, see_all) in a read group not everyone holds; an item that also
/// follows its project; and a chain of six models `c0` to `c5`, each following the next (a model
/// may not follow itself), one level longer than the hop limit.
fn module(p: &str) -> Module {
    let n = |s: &str| format!("{p}_{s}");
    let project = model(
        p,
        "project",
        PROJ,
        vec![
            f("name"),
            f("owner"),
            f("open").kind(FieldKind::Bool),
            f("members").kind(FieldKind::LongText),
        ],
        Access {
            own: Some("owner"),
            public_field: Some("open"),
            shared_with: Some("members"),
            see_all: vec![MGR],
            via: None,
        },
    );
    let item = model(
        p,
        "item",
        U,
        vec![
            f("title"),
            f("body").kind(FieldKind::LongText),
            f("n").kind(FieldKind::Number),
            f("amt").kind(FieldKind::Money),
            f("d").kind(FieldKind::Date),
            f("at").kind(FieldKind::Datetime),
            f("dec").kind(FieldKind::Decimal {
                precision: 18,
                scale: 4,
                round: None,
            }),
            f("flag").kind(FieldKind::Bool),
            f("st").select(&OPTS),
            f("project_id").reference(&n("project")),
            f("owner"),
            f("shared").kind(FieldKind::LongText),
            f("twice").kind(FieldKind::Number).computed("n * 2"),
            f("pic").kind(FieldKind::Image(0)),
            f("doc").kind(FieldKind::File(0)),
        ],
        Access {
            own: Some("owner"),
            public_field: Some("flag"),
            shared_with: Some("shared"),
            see_all: vec![MGR],
            via: Some("project_id"),
        },
    );
    let mut models = vec![project, item];
    for level in 0..LEVELS {
        let mut fields = vec![f("label"), f("owner")];
        let mut access = Access {
            own: Some("owner"),
            ..Access::default()
        };
        if level + 1 < LEVELS {
            fields.push(f("up_id").reference(&n(&format!("c{}", level + 1))));
            access.via = Some("up_id");
        }
        models.push(model(p, &format!("c{level}"), U, fields, access));
    }
    Module {
        id: p.into(),
        name: "Pushdown".into(),
        models,
        ..Module::default()
    }
}

/// The kinds of value the generator makes, by field.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum K {
    Text,
    Long,
    Members,
    Person,
    Num,
    Date,
    At,
    Dec,
    Bool,
    Sel,
    ProjectRef,
    /// A reference to an item (D105 Q8's rig).
    ItemRef,
    /// A reference to a record of the first level of the chain.
    LeadRef,
    Up,
    Computed,
    /// An image or a file: a blob id, which has no sort key and few operators.
    Blob,
    Id,
}

fn fields_of(model: &str) -> &'static [(&'static str, K)] {
    match model {
        "project" => &[
            ("name", K::Text),
            ("owner", K::Person),
            ("open", K::Bool),
            ("members", K::Members),
            ("id", K::Id),
        ],
        "item" => &[
            ("title", K::Text),
            ("body", K::Long),
            ("n", K::Num),
            ("amt", K::Num),
            ("d", K::Date),
            ("at", K::At),
            ("dec", K::Dec),
            ("flag", K::Bool),
            ("st", K::Sel),
            ("project_id", K::ProjectRef),
            ("owner", K::Person),
            ("shared", K::Members),
            ("twice", K::Computed),
            ("pic", K::Blob),
            ("doc", K::Blob),
            ("id", K::Id),
        ],
        "c5" => &[("label", K::Text), ("owner", K::Person), ("id", K::Id)],
        _ => &[
            ("label", K::Text),
            ("owner", K::Person),
            ("up_id", K::Up),
            ("id", K::Id),
        ],
    }
}

struct Ids {
    project: Vec<String>,
    item: Vec<String>,
    /// The records of `c0` to `c5`.
    chain: Vec<Vec<String>>,
    /// The records of `link` (only the rig of joins has any).
    link: Vec<String>,
}

struct Rig {
    d: Arc<Dispatcher>,
    p: String,
    ids: Ids,
    store: Store,
    _db: Option<obop_storage::testing::TestDb>,
}

fn json(s: &str) -> J {
    serde_json::from_str(s).unwrap_or(J::Null)
}

fn safe_text(r: &mut Rng, max: usize) -> String {
    let n = r.below(max + 1);
    (0..n).map(|_| *r.pick(SAFE)).collect()
}

fn word(r: &mut Rng) -> String {
    match r.below(10) {
        0..=5 => r.pick(&WORDS).to_string(),
        6 => {
            // A near miss of a word: one character more or different.
            let mut w: Vec<char> = r.pick(&WORDS).chars().collect();
            let i = r.below(w.len() + 1);
            w.insert(i, *r.pick(SAFE));
            w.into_iter().collect()
        }
        _ => safe_text(r, 8),
    }
}

/// An id in the form of a uuid, for the typed rig: every model has a `uuid` key there.
fn uuid_id_of(r: &mut Rng, i: usize) -> String {
    format!(
        "{:08x}-{:04x}-4000-8000-{:012x}",
        r.next() as u32,
        r.next() as u16,
        i
    )
}

fn id_of(r: &mut Rng, i: usize) -> String {
    let pre = *r.pick(&["", "", "A", "a", "_", "Z", "é", "0", "a-", "B"]);
    format!("{pre}{:03x}-{i}", r.next() & 0xfff)
}

/// A stored value of kind `k`: missing (6 percent), of the wrong JSON type (4 percent), or what
/// the kind's generator makes, which is itself sometimes invalid for the kind. `up` is the next
/// level of the chain, for `up_id`.
fn value(r: &mut Rng, k: K, ids: &Ids, up: &[String]) -> Option<J> {
    if r.chance(6) {
        return None;
    }
    if r.chance(4) {
        return Some(json(&gen_other(r)));
    }
    let other_model = |r: &mut Rng| -> String {
        if r.chance(50) {
            r.pick(&ids.item).clone()
        } else {
            r.pick(&ids.chain[0]).clone()
        }
    };
    Some(match k {
        K::Text => J::String(word(r)),
        K::Long => J::String(if r.chance(30) {
            format!("{} {}", word(r), word(r))
        } else {
            word(r)
        }),
        K::Members => J::String(gen_members(r)),
        K::Person => J::String(r.pick(&PEOPLE).to_string()),
        K::Num => {
            if r.chance(75) {
                J::from(r.below(21) as i64 - 10)
            } else {
                json(&gen_number(r))
            }
        }
        K::Date => J::String(if r.chance(80) {
            r.pick(&DATES).to_string()
        } else {
            gen_date(r)
        }),
        K::At => J::String(if r.chance(80) {
            r.pick(&INSTANTS).to_string()
        } else {
            gen_instant(r)
        }),
        K::Dec => {
            if r.chance(10) {
                json(&gen_number(r))
            } else if r.chance(75) {
                J::String(r.pick(&DECS).to_string())
            } else {
                J::String(gen_decimal(r))
            }
        }
        K::Bool => J::Bool(r.chance(40)),
        K::Sel => J::String(if r.chance(85) {
            r.pick(&OPTS).to_string()
        } else {
            r.pick(&["Open", "done ", "", "x", "OPEN"]).to_string()
        }),
        K::ProjectRef => J::String(match r.below(10) {
            0..=6 => r.pick(&ids.project).clone(),
            7 => other_model(r),
            8 => word(r),
            _ => String::new(),
        }),
        K::Up => J::String(match r.below(10) {
            0..=7 => r.pick(up).clone(),
            8 => r.pick(&ids.item).clone(),
            _ => String::new(),
        }),
        K::ItemRef => J::String(match r.below(10) {
            0..=6 => r.pick(&ids.item).clone(),
            7 => r.pick(&ids.chain[0]).clone(),
            8 => word(r),
            _ => String::new(),
        }),
        K::LeadRef => J::String(match r.below(10) {
            0..=6 => r.pick(&ids.chain[0]).clone(),
            7 => r.pick(&ids.item).clone(),
            8 => word(r),
            _ => String::new(),
        }),
        K::Blob => J::String(match r.below(4) {
            0 => format!("{:016x}{:016x}", r.next(), r.next()),
            1 => String::new(),
            _ => word(r),
        }),
        K::Computed | K::Id => unreachable!(),
    })
}

/// Whether the in-memory evaluator can key `v`, a value its column holds. The storage layer holds
/// a date and an instant as PostgreSQL does (D104, OR-47 (e)), but the evaluator of the command
/// layer holds the years 0001 to 9999 only, until the flag of the kinds `date` and `datetime` is
/// built: a value beyond has no key in memory and would sort differently from the database. The
/// differential leaves such values out, as it leaves out the dirty ones.
fn in_the_evaluators_range(ty: &obop_storage::typed::PgType, v: &J) -> bool {
    use obop_storage::typed::PgType;
    match (ty, v.as_str()) {
        (PgType::Date, Some(s)) => obop_values::datetime::parse_date(s).is_some(),
        (PgType::Timestamptz, Some(s)) => obop_values::datetime::canonical(s).is_ok_and(|c| c == s),
        _ => true,
    }
}

fn seed_data(
    store: &Store,
    p: &str,
    seed: u64,
    sizes: (usize, usize, usize),
    typed: Option<&Module>,
) -> Ids {
    let mut r = Rng(seed);
    let mk = |r: &mut Rng, i: usize| {
        if typed.is_some() {
            uuid_id_of(r, i)
        } else {
            id_of(r, i)
        }
    };
    let ids = Ids {
        project: (0..sizes.0).map(|i| mk(&mut r, i)).collect(),
        item: (0..sizes.1).map(|i| mk(&mut r, i)).collect(),
        chain: (0..LEVELS)
            .map(|_| (0..sizes.2).map(|i| mk(&mut r, i)).collect())
            .collect(),
        link: Vec::new(),
    };
    let mut lists: Vec<(String, &Vec<String>, &[String])> = vec![
        ("project".into(), &ids.project, &[]),
        ("item".into(), &ids.item, &[]),
    ];
    for level in 0..LEVELS {
        let up: &[String] = ids.chain.get(level + 1).map_or(&[], |v| v.as_slice());
        lists.push((format!("c{level}"), &ids.chain[level], up));
    }
    for (model, list, up) in lists {
        let model = model.as_str();
        let mut ops = Vec::new();
        for id in list.iter() {
            let mut fields = obop_storage::Fields::new();
            for (name, k) in fields_of(model) {
                if matches!(k, K::Computed | K::Id) {
                    continue;
                }
                // Owners are rare below the top of the chain, so a record is often visible only
                // through a far parent.
                if model.starts_with('c') && model != "c5" && *name == "owner" && !r.chance(12) {
                    continue;
                }
                if let Some(v) = value(&mut r, *k, &ids, up) {
                    // A typed table cannot hold a value its column cannot (D104 Decision 2): the
                    // dirty half of the proof stays with the document layout, and the typed run
                    // leaves those values out, for the database and the oracle alike. A value the
                    // column holds in another form (a decimal at the scale of its column) is
                    // written as the column holds it.
                    let v = match typed.and_then(|m| {
                        m.models
                            .iter()
                            .find(|d| d.name == format!("{p}_{model}"))
                            .and_then(|d| d.ext.typed.as_ref())
                            .and_then(|t| t.0.field(name))
                            .map(|f| {
                                f.ty.canon(&v, &[])
                                    .ok()
                                    .filter(|c| in_the_evaluators_range(&f.ty, c))
                            })
                    }) {
                        Some(Some(c)) => c,
                        Some(None) => continue,
                        None => v,
                    };
                    fields.insert((*name).to_string(), v);
                }
            }
            ops.push(Op::Insert {
                model: format!("{p}_{model}"),
                id: id.clone(),
                fields,
            });
        }
        for chunk in ops.chunks(200) {
            store.backend.apply(chunk).unwrap();
        }
    }
    ids
}

fn new_rig(
    store: Store,
    db: Option<obop_storage::testing::TestDb>,
    seed: u64,
    sizes: (usize, usize, usize),
) -> Rig {
    new_rig_with(store, db, seed, sizes, None)
}

/// Every model typed.
fn all_typed(_: &str) -> bool {
    true
}

/// The module with the models that `which` names (by their short names: `project`, `item`, `c0`
/// to `c5`) in the typed layout of D104: a `uuid` key, the columns of the field kinds, a few of
/// them of another exact type (`smallint`, `integer`) and every reference a `uuid` column. The
/// others stay documents, with `uuid` text as their ids.
fn typed_module(p: &str, which: &dyn Fn(&str) -> bool) -> Module {
    use obop_storage::typed::{IdDefault, IdType, PgType, TypedField, TypedSpec};
    let mut m = module(p);
    for def in m.models.iter_mut() {
        let model = def.name;
        let short = model.strip_prefix(&format!("{p}_")).unwrap_or(model);
        if !which(short) {
            continue;
        }
        let fields: Vec<TypedField> = def
            .fields
            .iter()
            .filter(|f| f.computed.is_none())
            .map(|f| {
                let ty = match (&f.kind, f.name) {
                    (FieldKind::Number, "n") => PgType::SmallInt,
                    (FieldKind::Money, "amt") => PgType::Integer,
                    (FieldKind::Number | FieldKind::Money, _) => PgType::BigInt,
                    (FieldKind::Ref(_), _) => PgType::Uuid,
                    (FieldKind::Date, _) => PgType::Date,
                    (FieldKind::Datetime, _) => PgType::Timestamptz,
                    (FieldKind::Bool, _) => PgType::Boolean,
                    (
                        FieldKind::Decimal {
                            precision, scale, ..
                        },
                        _,
                    ) => PgType::NumericPs {
                        precision: *precision,
                        scale: *scale,
                    },
                    _ => PgType::Text,
                };
                let mut tf = TypedField::new(f.name, ty);
                // Two text fields of the item declare their own collation, which is neither the
                // instance's nor each other's (D104 Decision 5 (c)).
                if model.ends_with("_item") {
                    match f.name {
                        "title" => tf.collation = Some("C".into()),
                        "body" => tf.collation = Some("und-x-icu".into()),
                        _ => {}
                    }
                }
                tf
            })
            .collect();
        let spec = TypedSpec::new(def.name, IdType::Uuid, IdDefault::None, fields, vec![])
            .expect("a typed spec");
        def.ext.typed = Some(obop_registry::TypedDecl(Arc::new(spec)));
    }
    m
}

fn new_rig_with(
    store: Store,
    db: Option<obop_storage::testing::TestDb>,
    seed: u64,
    sizes: (usize, usize, usize),
    typed: Option<&dyn Fn(&str) -> bool>,
) -> Rig {
    let p = format!("pd{}", &uuid::Uuid::now_v7().simple().to_string()[24..]);
    let d = Arc::new(Dispatcher::new());
    let m = match typed {
        Some(which) => typed_module(&p, which),
        None => module(&p),
    };
    let v = obop_registry::check_module(&m);
    assert!(v.is_empty(), "{v:?}");
    d.register_crud(&m, &store);
    d.query_pushdown().set_strict(true);
    d.query_pushdown().set_mode(Mode::Off);
    // obop's own text rules, so that the oracle with the switch off is the reference; the tests
    // of the database's rules at the end of this file set them.
    d.query_pushdown().set_text_rules(TextRules::Obop);
    d.query_pushdown()
        .set_candidate_cap(pushdown::DEFAULT_CANDIDATE_CAP);
    let ids = seed_data(&store, &p, seed, sizes, typed.map(|_| &m));
    Rig {
        d,
        p,
        ids,
        store,
        _db: db,
    }
}

/// A rig on a scratch PostgreSQL database, or `None` without `OBOP_TEST_POSTGRES_URL`.
fn pg_rig(seed: u64) -> Option<Rig> {
    let Some(db) = obop_storage::testing::TestDb::new() else {
        eprintln!("OBOP_TEST_POSTGRES_URL is not set: the pushdown test is skipped");
        return None;
    };
    let store = Store::open(db.url()).unwrap();
    Some(new_rig(store, Some(db), seed, (60, 420, 50)))
}

fn env_num(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(default)
}

fn principals() -> Vec<(&'static str, Principal)> {
    vec![
        ("admin", Principal::user("root", &[U, PROJ, ADMIN_GROUP])),
        ("see_all", Principal::user("mia", &[U, PROJ, MGR])),
        ("owner", Principal::user("ann", &[U, PROJ])),
        ("case", Principal::user("Ann", &[U, PROJ])),
        ("substring", Principal::user("joann", &[U, PROJ])),
        ("like_special", Principal::user("100%", &[U, PROJ])),
        ("no_parent_group", Principal::user("o'brien", &[U])),
        ("no_parent_group_2", Principal::user("x_y", &[U])),
        ("agent", Principal::agent("bob", &[U, PROJ], &[U, PROJ])),
    ]
}

/// A generated call.
#[derive(Clone, Debug)]
struct Q {
    model: &'static str,
    cmd: &'static str,
    input: BTreeMap<String, Value>,
    /// Uses only what this package pushes down completely (no computed field, no bucket, a text
    /// order in a language with a collation): the coverage guard expects `Push`.
    supported: bool,
}

fn t(s: &str) -> Value {
    Value::text(s)
}

fn obj(pairs: Vec<(&str, Value)>) -> Value {
    Value::Map(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn operand(r: &mut Rng, k: K, ids: &Ids) -> Value {
    match k {
        K::Text | K::Long | K::Blob => t(&word(r)),
        K::Members | K::Person => t(r.pick(&PEOPLE)),
        K::Num | K::Computed => Value::Int(r.below(25) as i64 - 12),
        K::Date => t(r.pick(&DATES)),
        K::At => t(r.pick(&INSTANTS)),
        K::Dec => t(r.pick(&DECS)),
        K::Bool => Value::Bool(r.chance(50)),
        K::Sel => t(r.pick(&OPTS)),
        K::ProjectRef => t(&if r.chance(80) {
            r.pick(&ids.project).clone()
        } else {
            r.pick(&ids.item).clone()
        }),
        K::Up => {
            let level = 1 + r.below(LEVELS - 1);
            t(r.pick(&ids.chain[level]))
        }
        K::ItemRef => t(&if r.chance(80) {
            r.pick(&ids.item).clone()
        } else {
            r.pick(&ids.project).clone()
        }),
        K::LeadRef => t(&if r.chance(80) {
            r.pick(&ids.chain[0]).clone()
        } else {
            r.pick(&ids.item).clone()
        }),
        K::Id => t(&match r.below(3) {
            0 => r.pick(&ids.project).clone(),
            1 => r.pick(&ids.item).clone(),
            _ => r.pick(&ids.chain[0]).clone(),
        }),
    }
}

/// A condition on a field of `model`; `false` when it is not one this package pushes down.
fn condition(r: &mut Rng, model: &str, ids: &Ids) -> (Value, bool) {
    let fields = fields_of(model);
    let (name, k) = *r.pick(fields);
    condition_for(r, name, k, ids)
}

/// A condition on the field `name` (or the path) of kind `k`.
fn condition_for(r: &mut Rng, name: &str, k: K, ids: &Ids) -> (Value, bool) {
    if k == K::Date && r.chance(8) {
        let (bucket, label) = *r.pick(&[
            ("year", "2026"),
            ("year", "2024"),
            ("month", "2026-04"),
            ("day", "2026-04-01"),
        ]);
        let op = *r.pick(&["eq", "ne", "gt", "lte"]);
        return (
            obj(vec![
                ("field", t(name)),
                ("op", t(op)),
                ("bucket", t(bucket)),
                ("value", t(label)),
            ]),
            false,
        );
    }
    let ops: &[&str] = match k {
        K::Text | K::Long | K::Members | K::Person => &[
            "eq", "ne", "in", "contains", "contains", "gt", "gte", "lt", "lte", "is_null",
        ],
        K::Bool | K::ProjectRef | K::ItemRef | K::LeadRef | K::Up | K::Id => {
            &["eq", "ne", "in", "is_null"]
        }
        // `eq` on an image or a file is refused when the call is read; both paths say so.
        K::Blob => &["is_null", "is_null", "ne", "eq"],
        _ => &["eq", "ne", "in", "gt", "gte", "lt", "lte", "is_null"],
    };
    let op = *r.pick(ops);
    let value = match op {
        "is_null" => Value::Bool(r.chance(50)),
        "in" => Value::List((0..r.below(5)).map(|_| operand(r, k, ids)).collect()),
        "contains" => t(r.pick(&[
            "a", "an", "%", "_", "\\", "0%", "x_", "A", "ä", "pple", "", " ", "nn", "item 1", "ø",
            "Ω", "i", "ı",
        ])),
        _ => operand(r, k, ids),
    };
    (
        obj(vec![("field", t(name)), ("op", t(op)), ("value", value)]),
        k != K::Computed,
    )
}

const LANGS: [(&str, bool); 12] = [
    ("en", true),
    ("de", true),
    ("sv", true),
    ("fi", true),
    ("pl", true),
    ("fr", true),
    ("es", true),
    ("de-CH", true),
    ("sv-FI", true),
    ("zh", false),
    ("nl", false),
    ("de-u-co-phonebk", false),
];

fn gen_query(r: &mut Rng, ids: &Ids) -> Q {
    let model = *r.pick(&["item", "item", "item", "item", "project", "c0", "c0", "c3"]);
    let mut input = BTreeMap::new();
    let mut supported = true;
    let aggregate = model == "item" && r.chance(12);
    let mut filter = Vec::new();
    for _ in 0..r.below(4) {
        let (c, ok) = condition(r, model, ids);
        supported &= ok;
        filter.push(c);
    }
    if !filter.is_empty() {
        input.insert("filter".into(), Value::List(filter));
    }
    let lang = r.chance(35).then(|| *r.pick(&LANGS));
    if let Some((l, _)) = lang {
        input.insert("lang".into(), t(l));
    }
    if aggregate {
        let mut group_by = Vec::new();
        for _ in 0..r.below(3) {
            group_by.push(t(r.pick(&["st", "flag", "owner", "d", "title"])));
        }
        let mut measures = vec![obj(vec![("op", t("count"))])];
        for _ in 0..r.below(3) {
            let (op, field) = *r.pick(&[
                ("sum", "n"),
                ("min", "amt"),
                ("max", "n"),
                ("avg", "amt"),
                ("sum", "dec"),
                ("max", "twice"),
            ]);
            measures.push(obj(vec![("op", t(op)), ("field", t(field))]));
        }
        input.insert(
            "aggregate".into(),
            obj(vec![
                ("group_by", Value::List(group_by)),
                ("measures", Value::List(measures)),
            ]),
        );
        return Q {
            model,
            cmd: "search",
            input,
            supported: false,
        };
    }
    let mut order = Vec::new();
    for _ in 0..r.below(3) {
        let (name, k) = *r.pick(fields_of(model));
        if k == K::Members {
            continue;
        }
        if k == K::Computed {
            supported = false;
        }
        if matches!(k, K::Text | K::Long | K::Person) && !lang.is_none_or(|(_, ok)| ok) {
            supported = false;
        }
        order.push(obj(vec![
            ("field", t(name)),
            ("dir", t(if r.chance(50) { "asc" } else { "desc" })),
        ]));
    }
    if !order.is_empty() {
        input.insert("order".into(), Value::List(order));
    }
    if r.chance(70) {
        input.insert("limit".into(), Value::Int(1 + r.below(40) as i64));
    }
    if r.chance(30) {
        input.insert("offset".into(), Value::Int(1 + r.below(20) as i64));
    }
    Q {
        model,
        cmd: if r.chance(60) { "list" } else { "search" },
        input,
        supported,
    }
}

type Answer = Result<Value, String>;

/// A cursor is sealed with a fresh nonce, so two answers never say it in the same bytes: what is
/// compared is whether there is one (`paging_tests` follows the cursors).
fn strip_cursor(v: Value) -> Value {
    match v {
        Value::Map(mut m) => {
            if let Some(n) = m.get_mut("next")
                && matches!(n, Value::Text(_))
            {
                *n = Value::text("(a cursor)");
            }
            Value::Map(m)
        }
        other => other,
    }
}

fn call(rig: &Rig, who: &Principal, q: &Q, mode: Mode) -> (Answer, Option<Strategy>) {
    rig.d.query_pushdown().set_mode(mode);
    pushdown::trace::LAST.with(|c| c.set(None));
    let out = rig
        .d
        .call(
            Surface::Rest,
            who,
            &mut Vault::new(),
            &format!("{}_{}.{}", rig.p, q.model, q.cmd),
            &Value::Map(q.input.clone()),
        )
        .map(|r| strip_cursor(r.value))
        .map_err(|e| format!("{e:?}"));
    rig.d.query_pushdown().set_mode(Mode::Off);
    (out, pushdown::trace::LAST.with(|c| c.get()))
}

/// The oracle's answer and the pushed answer, when they differ.
fn differs(rig: &Rig, who: &Principal, q: &Q) -> Option<(Answer, Answer)> {
    let (want, _) = call(rig, who, q, Mode::Off);
    let (got, _) = call(rig, who, q, Mode::On);
    (want != got).then_some((want, got))
}

/// Smaller forms of `q`: one condition, order key, aggregate part or paging option less.
fn smaller(q: &Q) -> Vec<Q> {
    let mut out = Vec::new();
    for key in ["filter", "order"] {
        if let Some(Value::List(items)) = q.input.get(key) {
            for i in 0..items.len() {
                let mut c = q.clone();
                let mut rest = items.clone();
                rest.remove(i);
                if rest.is_empty() {
                    c.input.remove(key);
                } else {
                    c.input.insert(key.into(), Value::List(rest));
                }
                out.push(c);
            }
        }
    }
    for key in ["limit", "offset", "lang"] {
        if q.input.contains_key(key) {
            let mut c = q.clone();
            c.input.remove(key);
            out.push(c);
        }
    }
    if let Some(Value::Map(a)) = q.input.get("aggregate") {
        for part in ["group_by", "measures"] {
            if let Some(Value::List(items)) = a.get(part) {
                for i in 0..items.len() {
                    if part == "measures" && items.len() == 1 {
                        continue;
                    }
                    let mut a2 = a.clone();
                    let mut rest = items.clone();
                    rest.remove(i);
                    a2.insert(part.into(), Value::List(rest));
                    let mut c = q.clone();
                    c.input.insert("aggregate".into(), Value::Map(a2));
                    out.push(c);
                }
            }
        }
    }
    out
}

/// The smallest form of `q` that still differs (greedy).
fn shrink(rig: &Rig, who: &Principal, q: &Q) -> Q {
    let mut cur = q.clone();
    'outer: loop {
        for c in smaller(&cur) {
            if differs(rig, who, &c).is_some() {
                cur = c;
                continue 'outer;
            }
        }
        return cur;
    }
}

fn short(a: &Answer) -> String {
    let s = format!("{a:?}");
    if s.chars().count() > 600 {
        format!("{}...", s.chars().take(600).collect::<String>())
    } else {
        s
    }
}

#[derive(Default, Debug)]
struct Tally {
    queries: usize,
    push: usize,
    finish: usize,
    oracle: usize,
    supported: usize,
    supported_pushed: usize,
    errors: usize,
    rows: usize,
    failures: Vec<String>,
}

/// Run `per` generated queries for every principal, comparing the oracle with the pushdown.
fn differential(rig: &Rig, seed: u64, per: usize, max_failures: usize) -> Tally {
    let mut t = Tally::default();
    for (pi, (kind, who)) in principals().iter().enumerate() {
        let mut r = Rng(seed ^ ((pi as u64 + 1) * 0x9E37_79B9));
        for qi in 0..per {
            let q = gen_query(&mut r, &rig.ids);
            let (want, _) = call(rig, who, &q, Mode::Off);
            let (got, strategy) = call(rig, who, &q, Mode::On);
            t.queries += 1;
            match strategy {
                Some(Strategy::Push) => t.push += 1,
                Some(Strategy::Finish) => t.finish += 1,
                _ => t.oracle += 1,
            }
            // A refused call (a model the principal may not read) takes no strategy.
            if q.supported && !q.input.contains_key("aggregate") && want.is_ok() {
                t.supported += 1;
                if strategy == Some(Strategy::Push) {
                    t.supported_pushed += 1;
                }
            }
            match &want {
                Err(_) => t.errors += 1,
                Ok(Value::List(l)) => t.rows += l.len(),
                Ok(_) => {}
            }
            if want != got && t.failures.len() < max_failures {
                let small = shrink(rig, who, &q);
                let (w2, g2) = differs(rig, who, &small).unwrap_or((want.clone(), got.clone()));
                t.failures.push(format!(
                    "seed {seed}, principal {kind}, query {qi}: {}.{} {:?}\n  shrunk to {}.{} {:?}\n  oracle: {}\n  pushed: {}",
                    q.model,
                    q.cmd,
                    q.input,
                    small.model,
                    small.cmd,
                    small.input,
                    short(&w2),
                    short(&g2)
                ));
            }
        }
    }
    t
}

#[test]
fn pushdown_differential() {
    let seed = env_num("OBOP_PUSHDOWN_SEED", 0x0D76_0001);
    let Some(rig) = pg_rig(seed) else { return };
    let per = env_num("OBOP_PUSHDOWN_PER_PRINCIPAL", 1500) as usize;
    let started = std::time::Instant::now();
    let t = differential(&rig, seed, per, 5);
    eprintln!(
        "pushdown_differential: seed {seed}, {} queries ({per} per principal) in {:.1} s: push {}, finish {}, oracle {}; {} errors (equal on both paths), {} rows compared; {} differences",
        t.queries,
        started.elapsed().as_secs_f64(),
        t.push,
        t.finish,
        t.oracle,
        t.errors,
        t.rows,
        t.failures.len()
    );
    assert!(t.failures.is_empty(), "{}", t.failures.join("\n\n"));
    assert!(t.rows > 0 && t.push > t.queries / 2, "{t:?}");
}

/// D104: the same differential, with every model in the typed layout (a table of its own, real
/// columns, `uuid` keys and references), against the in-memory evaluator. The values that a column
/// cannot hold are left out of the generated records, for the database and the oracle alike.
#[test]
fn typed_pushdown_differential() {
    let seed = env_num("OBOP_PUSHDOWN_SEED", 0x0D76_0104);
    let Some(db) = obop_storage::testing::TestDb::new() else {
        eprintln!("OBOP_TEST_POSTGRES_URL is not set: the typed pushdown test is skipped");
        return;
    };
    let store = Store::open(db.url()).unwrap();
    let rig = new_rig_with(store, Some(db), seed, (60, 420, 50), Some(&all_typed));
    // The records are in tables of their own, not in the document table.
    let mut c =
        postgres::Client::connect(rig._db.as_ref().unwrap().url(), postgres::NoTls).unwrap();
    let docs: i64 = c
        .query_one(
            "SELECT count(*) FROM obop_record WHERE model LIKE $1",
            &[&format!("{}\\_%", rig.p)],
        )
        .unwrap()
        .get(0);
    assert_eq!(docs, 0, "typed records must not be documents");
    let per = env_num("OBOP_PUSHDOWN_PER_PRINCIPAL", 600) as usize;
    let t = differential(&rig, seed, per, 5);
    eprintln!(
        "typed_pushdown_differential: seed {seed}, {} queries: push {}, finish {}, oracle {}; {} errors, {} rows compared; {} differences",
        t.queries,
        t.push,
        t.finish,
        t.oracle,
        t.errors,
        t.rows,
        t.failures.len()
    );
    assert!(t.failures.is_empty(), "{}", t.failures.join("\n\n"));
    assert!(t.rows > 0 && t.push > t.queries / 2, "{t:?}");
}

/// D104 Decision 5 (c): under the database's text rules a typed text field follows the collation
/// its column declares, and every other field the instance's. The title of an item is `"C"` and
/// its body `und-x-icu`, so the instance's collation is a third thing for both. A pushed query
/// (the collation in SQL) and the oracle in memory (which asks the database in that collation)
/// give the same answer, and an order by the title is byte order, not the instance's.
#[test]
fn typed_fields_follow_their_declared_collation() {
    let seed = env_num("OBOP_PUSHDOWN_SEED", 0x0D76_0106);
    let Some(db) = obop_storage::testing::TestDb::new() else {
        eprintln!("OBOP_TEST_POSTGRES_URL is not set: the typed collation test is skipped");
        return;
    };
    let store = Store::open(db.url()).unwrap();
    let rig = new_rig_with(store, Some(db), seed, (60, 420, 50), Some(&all_typed));
    let colls = database_collations(&rig);
    for need in ["C", "und-x-icu", "default"] {
        assert!(
            colls.iter().any(|c| c.as_str() == need),
            "{need}: {colls:?}"
        );
    }
    // The catalogue holds the collation of the column.
    let mut c =
        postgres::Client::connect(rig._db.as_ref().unwrap().url(), postgres::NoTls).unwrap();
    let have: String = c
        .query_one(
            "SELECT k.collname::text FROM pg_attribute a JOIN pg_collation k ON k.oid = a.attcollation \
             WHERE a.attrelid = to_regclass($1::text) AND a.attname = 'title'",
            &[&format!("\"{}_item\"", rig.p)],
        )
        .unwrap()
        .get(0);
    assert_eq!(have, "C");
    // An order by title under an instance collation that is not byte order: the see-all
    // principal reads the items in the byte order of their titles, the same on both paths.
    let see_all = &principals()[1].1;
    let mut input = BTreeMap::new();
    input.insert(
        "order".into(),
        Value::List(vec![obj(vec![("field", t("title")), ("dir", t("asc"))])]),
    );
    input.insert("limit".into(), Value::Int(400));
    let q = Q {
        model: "item",
        cmd: "search",
        input,
        supported: true,
    };
    rig.d
        .query_pushdown()
        .set_text_rules(TextRules::Database(CollName::new("und-x-icu").unwrap()));
    let (want, _) = call_db(&rig, see_all, &q, true);
    let (got, strategy) = call_db(&rig, see_all, &q, false);
    assert_eq!(strategy, Some(Strategy::Push));
    assert_eq!(
        want, got,
        "the oracle and the pushed query order the titles alike"
    );
    let titles: Vec<String> = match &got {
        Ok(Value::Map(m)) => match m.get("rows") {
            Some(Value::List(l)) => l
                .iter()
                .filter_map(|r| match r {
                    Value::Map(r) => match r.get("title") {
                        Some(Value::Text(s)) => Some(s.clone()),
                        _ => None,
                    },
                    _ => None,
                })
                .collect(),
            _ => vec![],
        },
        other => panic!("{other:?}"),
    };
    assert!(titles.len() > 50, "{}", titles.len());
    assert!(
        titles
            .windows(2)
            .all(|w| w[0].as_bytes() <= w[1].as_bytes()),
        "the titles are in byte order (their column's collation \"C\")"
    );
    rig.d.query_pushdown().set_text_rules(TextRules::Obop);
    // The generated queries, under three instance collations, on both paths.
    let per = env_num("OBOP_PUSHDOWN_DB_PER_PRINCIPAL", 120) as usize;
    let mut failures = Vec::new();
    for coll in ["default", "und-x-icu", "C"] {
        let coll = CollName::new(coll).unwrap();
        let t = database_differential(&rig, &coll, seed, per);
        eprintln!(
            "typed_fields_follow_their_declared_collation: instance collation {coll}, seed {seed}, {} queries: push {}, finish {}, oracle {}; {} errors, {} rows compared; {} differences",
            t.queries,
            t.push,
            t.finish,
            t.oracle,
            t.errors,
            t.rows,
            t.failures.len()
        );
        assert!(t.rows > 0 && t.push > t.queries / 2, "{coll}: {t:?}");
        failures.extend(t.failures);
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// D104 Decision 5 (d): a typed model with an integer key compares and orders its ids as numbers,
/// as the database orders the key, on every path (pushed SQL, the oracle in memory, and memory).
#[test]
fn an_integer_key_compares_and_orders_as_a_number() {
    if let Some(db) = obop_storage::testing::TestDb::new() {
        let store = Store::open(db.url()).unwrap();
        integer_key_cases(store, Some(db));
    } else {
        eprintln!("OBOP_TEST_POSTGRES_URL is not set: the integer key test skips PostgreSQL");
    }
    integer_key_cases(Store::open("memory:").unwrap(), None);
}

fn integer_key_cases(store: Store, db: Option<obop_storage::testing::TestDb>) {
    use obop_storage::typed::{IdDefault, IdType, PgType, TypedField, TypedSpec};
    let pg = db.is_some();
    let p = format!("pd{}", &uuid::Uuid::now_v7().simple().to_string()[24..]);
    let mut def = model(
        &p,
        "num",
        U,
        vec![f("label"), f("owner")],
        Access {
            own: Some("owner"),
            see_all: vec![MGR],
            ..Access::default()
        },
    );
    let spec = TypedSpec::new(
        def.name,
        IdType::BigInt,
        IdDefault::None,
        vec![
            TypedField::new("label", PgType::Text),
            TypedField::new("owner", PgType::Text),
        ],
        vec![],
    )
    .expect("a typed spec");
    def.ext.typed = Some(obop_registry::TypedDecl(Arc::new(spec)));
    let m = Module {
        id: p.clone(),
        name: "Numbers".into(),
        models: vec![def],
        ..Module::default()
    };
    assert!(obop_registry::check_module(&m).is_empty());
    let d = Arc::new(Dispatcher::new());
    d.register_crud(&m, &store);
    d.query_pushdown().set_strict(true);
    d.query_pushdown().set_text_rules(TextRules::Obop);
    let ids = ["2", "10", "9", "100", "-5", "33", "1", "1000", "20"];
    let ops: Vec<Op> = ids
        .iter()
        .map(|id| Op::Insert {
            model: format!("{p}_num"),
            id: (*id).to_string(),
            fields: [("label".to_string(), J::String(format!("n{id}")))]
                .into_iter()
                .collect(),
        })
        .collect();
    store.backend.apply(&ops).unwrap();
    let rig = Rig {
        d,
        p: p.clone(),
        ids: Ids {
            project: vec![],
            item: vec![],
            chain: vec![],
            link: vec![],
        },
        store,
        _db: db,
    };
    let see_all = &principals()[1].1;
    let mk = |filter: Vec<Value>, desc: Option<bool>| {
        let mut input = BTreeMap::new();
        if !filter.is_empty() {
            input.insert("filter".into(), Value::List(filter));
        }
        if let Some(desc) = desc {
            input.insert(
                "order".into(),
                Value::List(vec![obj(vec![
                    ("field", t("id")),
                    ("dir", t(if desc { "desc" } else { "asc" })),
                ])]),
            );
        }
        Q {
            model: "num",
            cmd: "search",
            input,
            supported: true,
        }
    };
    let cond = |op: &str, v: Value| obj(vec![("field", t("id")), ("op", t(op)), ("value", v)]);
    let nums = |v: &[&str]| v.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
    // Every record ties on `owner` (none has one), so the ties of the order are the whole order:
    // they end at the key as a number on both paths (the owner's ruling of 2026-12-02, Q176).
    let tie_q = |dir: &str| Q {
        model: "num",
        cmd: "search",
        input: [(
            "order".to_string(),
            Value::List(vec![obj(vec![("field", t("owner")), ("dir", t(dir))])]),
        )]
        .into_iter()
        .collect(),
        supported: true,
    };
    let cases: Vec<(Q, Vec<String>)> = vec![
        (
            tie_q("asc"),
            nums(&["-5", "1", "2", "9", "10", "20", "33", "100", "1000"]),
        ),
        (
            tie_q("desc"),
            nums(&["-5", "1", "2", "9", "10", "20", "33", "100", "1000"]),
        ),
        (
            mk(vec![], Some(false)),
            nums(&["-5", "1", "2", "9", "10", "20", "33", "100", "1000"]),
        ),
        (
            mk(vec![], Some(true)),
            nums(&["1000", "100", "33", "20", "10", "9", "2", "1", "-5"]),
        ),
        (
            mk(vec![cond("gt", t("9"))], Some(false)),
            nums(&["10", "20", "33", "100", "1000"]),
        ),
        (
            mk(vec![cond("lte", t("10")), cond("gte", t("1"))], Some(false)),
            nums(&["1", "2", "9", "10"]),
        ),
        (
            mk(vec![cond("lt", t("2"))], Some(false)),
            nums(&["-5", "1"]),
        ),
        (
            mk(
                vec![cond("in", Value::List(vec![t("100"), t("2"), t("7")]))],
                Some(false),
            ),
            nums(&["2", "100"]),
        ),
        (
            mk(vec![cond("ne", t("33"))], Some(true)),
            nums(&["1000", "100", "20", "10", "9", "2", "1", "-5"]),
        ),
        (mk(vec![cond("eq", t("1000"))], None), nums(&["1000"])),
        // Beyond the key's range and as text of the key: still the number it is.
        (
            mk(vec![cond("gt", t("99999999999"))], None),
            Vec::<String>::new(),
        ),
    ];
    for coll in [None, Some("default")] {
        rig.d.query_pushdown().set_text_rules(match coll {
            None => TextRules::Obop,
            Some(c) => TextRules::Database(CollName::new(c).unwrap()),
        });
        for (q, want) in &cases {
            let (oracle, _) = call(&rig, see_all, q, Mode::Off);
            let (pushed, strategy) = call(&rig, see_all, q, Mode::On);
            assert_eq!(oracle, pushed, "{:?}", q.input);
            assert_eq!(ids_of(&oracle), *want, "{:?} under {coll:?}", q.input);
            if pg && q.input.contains_key("order") {
                assert_eq!(strategy, Some(Strategy::Push), "{:?}", q.input);
            }
        }
        // `contains` reads the key as its text, on both paths.
        let q = mk(
            vec![obj(vec![
                ("field", t("id")),
                ("op", t("contains")),
                ("value", t("0")),
            ])],
            Some(false),
        );
        let (oracle, _) = call(&rig, see_all, &q, Mode::Off);
        let (pushed, _) = call(&rig, see_all, &q, Mode::On);
        assert_eq!(oracle, pushed);
        assert_eq!(ids_of(&oracle), nums(&["10", "20", "100", "1000"]));
        // A text that is not a whole number is refused as the database refuses it, the same on
        // both paths.
        let q = mk(vec![cond("eq", t("abc"))], None);
        let (oracle, _) = call(&rig, see_all, &q, Mode::Off);
        let (pushed, _) = call(&rig, see_all, &q, Mode::On);
        assert_eq!(oracle, pushed);
        assert!(
            matches!(&oracle, Err(e) if e.contains("not a whole number")),
            "{oracle:?}"
        );
    }
    rig.d.query_pushdown().set_text_rules(TextRules::Obop);
}

/// D104: memory and SQLite keep a typed model as documents under the same contract: the same
/// seed lands, ids are the key's own form, and a value its column cannot hold is not stored.
#[test]
fn a_typed_model_on_memory_and_sqlite_holds_the_same_records() {
    let seed = 0x0D76_0105;
    let sqlite = obop_storage::testing::TempPath::new("typed-sqlite");
    let mut seen = Vec::new();
    for url in ["memory:".to_string(), sqlite.url()] {
        let store = Store::open(&url).unwrap();
        let rig = new_rig_with(store, None, seed, (6, 20, 5), Some(&all_typed));
        let item = format!("{}_item", rig.p);
        let mut rows = rig.store.backend.list(&item).unwrap();
        assert_eq!(rows.len(), 20);
        for (id, rec) in &rows {
            assert_eq!(id.len(), 36, "a uuid key: {id}");
            // Only values the columns hold, in the form the columns hold them.
            for (k, v) in rec {
                assert!(!v.is_null(), "{k}");
            }
        }
        rows.sort_by(|a, b| a.0.cmp(&b.0));
        seen.push(rows);
        // A write the contract refuses is refused here too.
        let id = rig.ids.item[0].clone();
        let bad = rig.store.backend.apply(&[Op::Merge {
            model: item.clone(),
            id,
            patch: json("{\"n\": 99999}").as_object().unwrap().clone(),
        }]);
        assert!(bad.is_err(), "a smallint out of range");
    }
    assert_eq!(seen[0], seen[1], "memory and SQLite hold the same records");
}

#[test]
fn pushdown_coverage_guard() {
    // An all-fallback run must not pass: of the queries that use only what this package pushes
    // down, at least 95 percent are answered by `Push`.
    let seed = env_num("OBOP_PUSHDOWN_SEED", 0x0D76_0002);
    let Some(rig) = pg_rig(seed) else { return };
    let t = differential(&rig, seed, 120, 3);
    assert!(t.failures.is_empty(), "{}", t.failures.join("\n\n"));
    let share = t.supported_pushed as f64 / t.supported.max(1) as f64;
    eprintln!(
        "pushdown_coverage_guard: {} of {} supported queries pushed ({:.1} percent)",
        t.supported_pushed,
        t.supported,
        share * 100.0
    );
    assert!(t.supported > 300, "{t:?}");
    assert!(share >= 0.95, "{t:?}");
}

/// A mistake of the emitter, the lowering or the rule compiler, switched on for this thread.
#[derive(Clone, Copy, Debug)]
enum Mistake {
    Sql(Mutant),
    Cmd(Cmd),
}

fn set_mistake(m: Option<Mistake>) {
    obop_storage::pg_sql::mutants::set(match m {
        Some(Mistake::Sql(x)) => Some(x),
        _ => None,
    });
    pushdown::mutants::set(match m {
        Some(Mistake::Cmd(x)) => Some(x),
        _ => None,
    });
}

#[test]
fn pushdown_mutants_are_caught() {
    let seed = env_num("OBOP_PUSHDOWN_SEED", 0x0D76_0003);
    let Some(rig) = pg_rig(seed) else { return };
    mutants_are_caught(&rig, seed);
}

/// D104 Decision 15: the same deliberate mistakes, with every model in the typed layout.
#[test]
fn pushdown_mutants_are_caught_typed() {
    let seed = env_num("OBOP_PUSHDOWN_SEED", 0x0D76_0103);
    let Some(rig) = typed_pg_rig(seed, &all_typed) else {
        return;
    };
    mutants_are_caught(&rig, seed);
}

/// A rig on a scratch PostgreSQL database with the models `which` names in the typed layout, or
/// `None` without `OBOP_TEST_POSTGRES_URL`.
fn typed_pg_rig(seed: u64, which: &dyn Fn(&str) -> bool) -> Option<Rig> {
    let Some(db) = obop_storage::testing::TestDb::new() else {
        eprintln!("OBOP_TEST_POSTGRES_URL is not set: the typed pushdown test is skipped");
        return None;
    };
    let store = Store::open(db.url()).unwrap();
    Some(new_rig_with(
        store,
        Some(db),
        seed,
        (60, 420, 50),
        Some(which),
    ))
}

fn mutants_are_caught(rig: &Rig, seed: u64) {
    // Every deliberate mistake must be caught within 2,000 queries: by a difference from the
    // oracle, or by the gate refusing a row (an error, since the tests are strict).
    let all: Vec<Mistake> = Mutant::ALL
        .iter()
        // The mistake of the keyset arms needs a cursor: `paging_tests` looks for it.
        .filter(|m| **m != Mutant::KeysetInclusive)
        .map(|m| Mistake::Sql(*m))
        .chain(pushdown::mutants::ALL.iter().map(|m| Mistake::Cmd(*m)))
        .collect();
    assert_eq!(
        all.len(),
        17,
        "D76 names seventeen mistakes: twelve of the emitter, five of the lowering and the rule compiler"
    );
    let who = principals();
    let mut missed = Vec::new();
    let mut report = Vec::new();
    // The mistakes of the database's text rules are looked for under those rules, in a
    // collation whose order is not byte order: the reference is then the same rules in memory.
    let colls = database_collations(rig);
    let coll = colls
        .iter()
        .find(|c| c.as_str() == "und-x-icu")
        .or_else(|| colls.iter().find(|c| c.as_str() != "C"))
        .cloned();
    for m in &all {
        let database = matches!(m, Mistake::Sql(x) if Mutant::DATABASE_RULES.contains(x));
        if database {
            let Some(c) = &coll else {
                missed.push(format!("{m:?} (no collation other than C)"));
                continue;
            };
            rig.d
                .query_pushdown()
                .set_text_rules(TextRules::Database(c.clone()));
        }
        let mut r = Rng(seed);
        let mut caught = None;
        for k in 0..2000 {
            let q = gen_query(&mut r, &rig.ids);
            let p = &who[k % who.len()].1;
            let (want, _) = if database {
                call_db(rig, p, &q, true)
            } else {
                call(rig, p, &q, Mode::Off)
            };
            set_mistake(Some(*m));
            let (got, _) = call(rig, p, &q, Mode::On);
            set_mistake(None);
            if want != got {
                caught = Some(k);
                break;
            }
        }
        rig.d.query_pushdown().set_text_rules(TextRules::Obop);
        match caught {
            Some(k) => report.push(format!("{m:?} after {} queries", k + 1)),
            None => missed.push(format!("{m:?}")),
        }
    }
    eprintln!("pushdown_mutants_are_caught: {}", report.join(", "));
    assert!(
        missed.is_empty(),
        "not caught within 2,000 queries: {missed:?}"
    );
}

fn ids_of(a: &Answer) -> Vec<String> {
    let rows = match a {
        Ok(Value::List(l)) => l.clone(),
        Ok(Value::Map(m)) => match m.get("rows") {
            Some(Value::List(l)) => l.clone(),
            _ => vec![],
        },
        _ => vec![],
    };
    rows.iter()
        .map(|v| match v {
            Value::Map(m) => match m.get("id") {
                Some(Value::Text(t)) => t.clone(),
                _ => String::new(),
            },
            _ => String::new(),
        })
        .collect()
}

fn total_of(a: &Answer) -> Option<i64> {
    match a {
        Ok(Value::Map(m)) => match m.get("total") {
            Some(Value::Int(n)) => Some(*n),
            _ => None,
        },
        _ => None,
    }
}

#[test]
fn pushdown_metamorphic() {
    let seed = env_num("OBOP_PUSHDOWN_SEED", 0x0D76_0004);
    let Some(rig) = pg_rig(seed) else { return };
    metamorphic(&rig, seed);
}

/// D104 Decision 15: the same relations, with every model in the typed layout.
#[test]
fn pushdown_metamorphic_typed() {
    let seed = env_num("OBOP_PUSHDOWN_SEED", 0x0D76_0107);
    let Some(rig) = typed_pg_rig(seed, &all_typed) else {
        return;
    };
    metamorphic(&rig, seed);
}

fn metamorphic(rig: &Rig, seed: u64) {
    // With the switch on: pages concatenate to the unpaged answer, the total does not depend on
    // the page, and an added condition never adds a row.
    let who = principals();
    let mut r = Rng(seed);
    let mut checked = 0;
    for k in 0..240 {
        let mut q = gen_query(&mut r, &rig.ids);
        if q.input.contains_key("aggregate") {
            continue;
        }
        q.cmd = "search";
        q.input.remove("limit");
        q.input.remove("offset");
        let p = &who[k % who.len()].1;
        let (full, _) = call(rig, p, &q, Mode::On);
        if full.is_err() {
            continue;
        }
        let all = ids_of(&full);
        let total = total_of(&full).unwrap();
        assert_eq!(all.len() as i64, total, "{q:?}");
        let size = 1 + r.below(7);
        let mut paged = Vec::new();
        let mut offset = 0;
        loop {
            let mut page = q.clone();
            page.input.insert("limit".into(), Value::Int(size as i64));
            page.input
                .insert("offset".into(), Value::Int(offset as i64));
            let (a, _) = call(rig, p, &page, Mode::On);
            assert_eq!(total_of(&a), Some(total), "the total of a page: {page:?}");
            let ids = ids_of(&a);
            if ids.is_empty() {
                break;
            }
            paged.extend(ids);
            offset += size;
            if offset > all.len() + size {
                break;
            }
        }
        assert_eq!(paged, all, "pages concatenate: {q:?}");
        let mut narrower = q.clone();
        let (c, _) = condition(&mut r, q.model, &rig.ids);
        match narrower.input.get_mut("filter") {
            Some(Value::List(l)) if l.len() < 8 => l.push(c),
            Some(_) => continue,
            None => {
                narrower.input.insert("filter".into(), Value::List(vec![c]));
            }
        }
        let (n, _) = call(rig, p, &narrower, Mode::On);
        if n.is_ok() {
            let fewer = ids_of(&n);
            assert!(
                fewer.iter().all(|id| all.contains(id)),
                "a condition added rows: {narrower:?}"
            );
        }
        checked += 1;
    }
    assert!(checked > 100, "{checked}");
}

#[test]
fn rule_compile_matches_gate() {
    // The compiled row rule lets through exactly what the gate does, in the database's order.
    // Every principal and every model with no condition, then random conditions, orders and
    // pages, on several rigs with different random records. `OBOP_RULE_COMPILE_RIGS` (default 4)
    // sets how many rigs; the counted figure is printed. The plan's 100,000 records are reached
    // with `OBOP_RULE_COMPILE_RIGS=60` or more.
    let rigs = env_num("OBOP_RULE_COMPILE_RIGS", 4);
    let per = env_num("OBOP_RULE_COMPILE_PER_PRINCIPAL", 150) as usize;
    let mut records = 0u64;
    let mut queries = 0usize;
    for n in 0..rigs {
        let seed = 0x0D76_0005 + n * 0x1_0001;
        let Some(rig) = pg_rig(seed) else {
            return;
        };
        for (kind, who) in principals() {
            for model in ["project", "item", "c0", "c1", "c4", "c5"] {
                let q = Q {
                    model,
                    cmd: "search",
                    input: BTreeMap::new(),
                    supported: true,
                };
                let (want, _) = call(&rig, &who, &q, Mode::Off);
                let (got, s) = call(&rig, &who, &q, Mode::On);
                assert_eq!(want, got, "seed {seed} {kind} {model}");
                if want.is_ok() {
                    assert_eq!(s, Some(Strategy::Push), "seed {seed} {kind} {model}");
                }
                // Every record of the model is judged by the rule for this principal: the
                // administrator's total is the number of records the model has.
                let all = Q {
                    model,
                    cmd: "search",
                    input: BTreeMap::new(),
                    supported: true,
                };
                let (everything, _) = call(&rig, &principals()[0].1, &all, Mode::Off);
                records += total_of(&everything).unwrap_or(0).max(0) as u64;
            }
        }
        // Random shapes of the rest of the call: the rule is combined with each of them.
        let t = differential(&rig, seed, per, 3);
        assert!(t.failures.is_empty(), "{}", t.failures.join("\n\n"));
        queries += t.queries;
    }
    eprintln!(
        "rule_compile_matches_gate: {rigs} rigs, {queries} random queries, {records} record judgements (a record and a principal) with no condition, answers equal to the gate"
    );
    assert!(records > 0);
}

/// D104 Decision 15: the compiled row rules of typed models, every model typed.
#[test]
fn rule_compile_matches_gate_typed() {
    let Some(rig) = typed_pg_rig(0x0D76_0108, &all_typed) else {
        return;
    };
    rule_compile(&rig);
}

/// A typed model may follow a document parent and a document model a typed one: the row rule
/// joins each parent in its own table. Three splits of the same models: the root typed and its
/// parents documents, the root a document and its parents typed, and a chain whose levels
/// alternate. The compiled rules are pushed and give the gate's answer; the proof of the queries
/// is `pushdown_differential_mixed_layouts`.
#[test]
fn a_parent_in_the_other_layout_joins_its_own_table() {
    for (name, which) in mixed_splits() {
        let Some(rig) = typed_pg_rig(0x0D76_0109, which) else {
            return;
        };
        eprintln!("a_parent_in_the_other_layout_joins_its_own_table: {name}");
        rule_compile(&rig);
    }
}

type Split = (&'static str, &'static dyn Fn(&str) -> bool);

fn mixed_splits() -> [Split; 3] {
    [
        ("root typed, parents documents", &|m: &str| m == "item"),
        ("root document, parents typed", &|m: &str| m != "item"),
        ("alternating chain", &|m: &str| {
            matches!(m, "project" | "c0" | "c2" | "c4")
        }),
    ]
}

/// D104 Decision 15: the differential against the oracle with the layouts mixed.
#[test]
fn pushdown_differential_mixed_layouts() {
    let seed = env_num("OBOP_PUSHDOWN_SEED", 0x0D76_010A);
    let per = env_num("OBOP_PUSHDOWN_PER_PRINCIPAL", 300) as usize;
    for (name, which) in mixed_splits() {
        let Some(rig) = typed_pg_rig(seed, which) else {
            return;
        };
        let t = differential(&rig, seed, per, 5);
        eprintln!(
            "pushdown_differential_mixed_layouts ({name}): {} queries: push {}, finish {}, oracle {}; {} errors, {} rows compared; {} differences",
            t.queries,
            t.push,
            t.finish,
            t.oracle,
            t.errors,
            t.rows,
            t.failures.len()
        );
        assert!(t.failures.is_empty(), "{name}: {}", t.failures.join("\n\n"));
        assert!(t.rows > 0 && t.push > t.queries / 2, "{name}: {t:?}");
    }
}

fn rule_compile(rig: &Rig) {
    // Every principal, every model, no condition: the compiled rule lets through exactly what the
    // gate does, in the database's order.
    for (kind, who) in principals() {
        for model in ["project", "item", "c0", "c1", "c4", "c5"] {
            let q = Q {
                model,
                cmd: "search",
                input: BTreeMap::new(),
                supported: true,
            };
            let (want, _) = call(rig, &who, &q, Mode::Off);
            let (got, s) = call(rig, &who, &q, Mode::On);
            assert_eq!(want, got, "{kind} {model}");
            if want.is_ok() {
                assert_eq!(s, Some(Strategy::Push), "{kind} {model}");
            }
        }
    }
}

/// Records seeded by `rule_compile_matches_gate_at_scale` (`OBOP_RULE_RECORDS`; the plan of Q2
/// says 100,000).
const RULE_RECORDS: u64 = 100_000;

#[test]
fn rule_compile_matches_gate_at_scale() {
    // The compiled row rule against the gate on 100,000 random records, hostile values among
    // them: for every kind of caller and every model, the whole answer (every record the caller
    // may see, in order, and the total) is the same with the rule compiled into the `WHERE` as
    // with the gate over every record in memory. The rule is also the only thing that decides
    // here: no condition, no paging, so a record the rule hides or shows wrongly is a difference
    // of the answer. Seeded: the same records every run (`OBOP_PUSHDOWN_SEED` changes them).
    let n = env_num("OBOP_RULE_RECORDS", RULE_RECORDS) as usize;
    let seed = env_num("OBOP_PUSHDOWN_SEED", 0x0D76_0A02);
    let Some(db) = obop_storage::testing::TestDb::new() else {
        eprintln!("OBOP_TEST_POSTGRES_URL is not set: the pushdown test is skipped");
        return;
    };
    let sizes = (n * 6 / 100, n * 60 / 100, n * 34 / 100 / LEVELS);
    // The whole answer of a model of tens of thousands of records can outlast the statement time
    // limits of a production pool on a loaded machine (a CI runner): this test compares answers,
    // it does not measure speed, so the limits are off here (the server's own, none).
    let pool = obop_storage::PgPoolConfig {
        point_ms: None,
        list_ms: None,
        aggregate_ms: None,
        batch_ms: None,
        ..Default::default()
    };
    let store = Store::over(obop_storage::open_with(db.url(), Some(pool)).unwrap());
    let rig = new_rig(store, Some(db), seed, sizes);
    let total = sizes.0 + sizes.1 + sizes.2 * LEVELS;
    assert!(total * 100 >= n * 99, "{total} records for {n}");
    let mut seen_rows = 0usize;
    let mut kinds_with_rows = 0usize;
    for (kind, who) in principals() {
        let mut any = false;
        for model in ["project", "item", "c0", "c1", "c2", "c3", "c4", "c5"] {
            let q = Q {
                model,
                cmd: "search",
                input: BTreeMap::new(),
                supported: true,
            };
            let (want, _) = call(&rig, &who, &q, Mode::Off);
            let (got, s) = call(&rig, &who, &q, Mode::On);
            assert_eq!(want, got, "{kind} {model}");
            if want.is_ok() {
                assert_eq!(s, Some(Strategy::Push), "{kind} {model}");
                let rows = ids_of(&want).len();
                assert_eq!(total_of(&want), Some(rows as i64), "{kind} {model}");
                seen_rows += rows;
                any |= rows > 0;
            }
        }
        kinds_with_rows += usize::from(any);
    }
    // The comparison has to have had something to compare, for most callers.
    assert!(seen_rows > n, "only {seen_rows} records were compared");
    assert!(kinds_with_rows >= 7, "{kinds_with_rows}");
    eprintln!("rule_compile_matches_gate_at_scale: {total} records, {seen_rows} rows compared");
}

#[test]
fn aggregate_input_identical() {
    let seed = 0x0D76_0006;
    let Some(rig) = pg_rig(seed) else { return };
    let who = principals();
    let mut r = Rng(seed);
    let mut n = 0;
    while n < 300 {
        let q = gen_query(&mut r, &rig.ids);
        if !q.input.contains_key("aggregate") {
            continue;
        }
        let p = &who[n % who.len()].1;
        let (want, _) = call(&rig, p, &q, Mode::Off);
        let (got, s) = call(&rig, p, &q, Mode::On);
        assert_eq!(want, got, "{q:?}");
        if want.is_ok() {
            assert_eq!(s, Some(Strategy::Finish), "{q:?}");
        }
        n += 1;
    }
}

fn computed_query(limit: i64) -> Q {
    let mut input = BTreeMap::new();
    input.insert(
        "filter".into(),
        Value::List(vec![obj(vec![
            ("field", t("twice")),
            ("op", t("gte")),
            ("value", Value::Int(-100)),
        ])]),
    );
    input.insert(
        "order".into(),
        Value::List(vec![obj(vec![("field", t("twice")), ("dir", t("desc"))])]),
    );
    input.insert("limit".into(), Value::Int(limit));
    Q {
        model: "item",
        cmd: "search",
        input,
        supported: false,
    }
}

#[test]
fn finish_bounds() {
    // A computed filter is finished in memory over the candidates the database returns; more
    // candidates than the cap is an error that asks for a narrower filter, never a truncation.
    let Some(rig) = pg_rig(0x0D76_0007) else {
        return;
    };
    let admin = &principals()[0].1;
    let q = computed_query(5);
    let (want, _) = call(&rig, admin, &q, Mode::Off);
    let (got, s) = call(&rig, admin, &q, Mode::On);
    assert_eq!(want, got);
    assert_eq!(s, Some(Strategy::Finish));
    rig.d.query_pushdown().set_candidate_cap(50);
    let (capped, _) = call(&rig, admin, &q, Mode::On);
    let e = capped.unwrap_err();
    assert!(
        e.contains("too many candidates") && e.contains("narrow the filter"),
        "{e}"
    );
    // Exactly at the cap is still answered: a narrow filter on a stored field first.
    let mut narrow = q.clone();
    if let Some(Value::List(l)) = narrow.input.get_mut("filter") {
        l.push(obj(vec![
            ("field", t("n")),
            ("op", t("eq")),
            ("value", Value::Int(3)),
        ]));
    }
    rig.d.query_pushdown().set_candidate_cap(0);
    let (all, _) = call(&rig, admin, &narrow, Mode::On);
    let total = total_of(&all).unwrap();
    assert!(total > 0 && total < 50, "{total}");
    rig.d.query_pushdown().set_candidate_cap(50);
    let (w, _) = call(&rig, admin, &narrow, Mode::Off);
    let (g, _) = call(&rig, admin, &narrow, Mode::On);
    assert_eq!(w, g);
    // The boundary itself: the candidates are the records that meet the stored condition alone.
    let mut stored_only = narrow.clone();
    if let Some(Value::List(l)) = stored_only.input.get_mut("filter") {
        l.remove(0);
    }
    stored_only.input.remove("order");
    stored_only.input.remove("limit");
    rig.d.query_pushdown().set_candidate_cap(0);
    let (stored, _) = call(&rig, admin, &stored_only, Mode::On);
    let candidates = total_of(&stored).unwrap() as u64;
    assert!(candidates > 0 && candidates < 50, "{candidates}");
    rig.d.query_pushdown().set_candidate_cap(candidates);
    let (at_cap, s) = call(&rig, admin, &narrow, Mode::On);
    assert_eq!(at_cap, w, "exactly at the cap is answered");
    assert_eq!(s, Some(Strategy::Finish));
    rig.d.query_pushdown().set_candidate_cap(candidates - 1);
    let (over, _) = call(&rig, admin, &narrow, Mode::On);
    assert!(
        matches!(&over, Err(e) if e.contains("too many candidates")),
        "one over the cap is refused: {over:?}"
    );
    rig.d
        .query_pushdown()
        .set_candidate_cap(pushdown::DEFAULT_CANDIDATE_CAP);
}

/// The shadow and collation counters are process-wide: the tests that read them take turns, so
/// another test's increment cannot satisfy their assertions (the lookup tests of D76 Q9 too).
pub(crate) static COUNTERS: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn shadow_mode_counts_a_mismatch() {
    let _turn = COUNTERS.lock().unwrap_or_else(|e| e.into_inner());
    // Shadow mode answers with the oracle and counts the difference of the pushed answer.
    let Some(rig) = pg_rig(0x0D76_0008) else {
        return;
    };
    let admin = &principals()[0].1;
    let mut input = BTreeMap::new();
    input.insert(
        "order".into(),
        Value::List(vec![obj(vec![("field", t("n")), ("dir", t("asc"))])]),
    );
    input.insert("limit".into(), Value::Int(30));
    let q = Q {
        model: "item",
        cmd: "search",
        input,
        supported: true,
    };
    let (want, _) = call(&rig, admin, &q, Mode::Off);
    let before = pushdown::metrics();
    let (same, _) = call(&rig, admin, &q, Mode::Shadow);
    assert_eq!(same, want);
    let mid = pushdown::metrics();
    assert!(mid.shadow_same > before.shadow_same, "{before:?} {mid:?}");
    set_mistake(Some(Mistake::Sql(Mutant::NullsFlipped)));
    let (shadowed, _) = call(&rig, admin, &q, Mode::Shadow);
    set_mistake(None);
    assert_eq!(shadowed, want, "shadow mode returns the oracle's answer");
    let after = pushdown::metrics();
    assert!(
        after.shadow_different > mid.shadow_different,
        "{mid:?} {after:?}"
    );
}

#[test]
fn kill_switch_off_uses_the_oracle() {
    let admin = principals()[0].1.clone();
    let q = Q {
        model: "item",
        cmd: "list",
        input: BTreeMap::new(),
        supported: true,
    };
    // Off is the default and never asks the database to evaluate a query.
    let mem = new_rig(Store::open("memory:").unwrap(), None, 1, (5, 20, 5));
    assert_eq!(mem.d.query_pushdown().mode(), Mode::Off);
    let (_, s) = call(&mem, &admin, &q, Mode::Off);
    assert_eq!(s, None);
    // A store without the pushdown answers in memory even when it is on.
    let (a, s) = call(&mem, &admin, &q, Mode::On);
    assert_eq!(s, Some(Strategy::Oracle));
    assert_eq!(ids_of(&a).len(), 20);
    let Some(rig) = pg_rig(0x0D76_0009) else {
        return;
    };
    let (want, s) = call(&rig, &admin, &q, Mode::Off);
    assert_eq!(s, None);
    let (got, s) = call(&rig, &admin, &q, Mode::On);
    assert_eq!(s, Some(Strategy::Push));
    assert_eq!(want, got);
    let _ = &rig.store;
}

// ---- the database's text rules (D76 Decision 5) ------------------------------------------------

/// The collations of the database's text rules that the test server has: `default` (the
/// database's own), `C`, ICU's root and libc `en_US.utf8`, where they exist and are
/// deterministic.
fn database_collations(rig: &Rig) -> Vec<CollName> {
    ["default", "C", "und-x-icu", "en_US.utf8"]
        .iter()
        .filter_map(|n| {
            let c = CollName::new(n).unwrap();
            let probe = CollationProbe {
                expected: pushdown::probe().expected.clone(),
                database: Some(c.clone()),
            };
            let caps = rig.store.backend.ensure_query_support(&probe).ok()?;
            caps.follows(&c).then_some(c)
        })
        .collect()
}

/// A call with the switch on under the rules the rig has set: through the database (`Push`,
/// `Finish`), or, `forced`, through the oracle, which follows the same rules in memory by asking
/// the database for the order and the matches of its strings.
fn call_db(rig: &Rig, who: &Principal, q: &Q, forced: bool) -> (Answer, Option<Strategy>) {
    pushdown::force::ORACLE.with(|c| c.set(forced));
    let (out, strategy) = call(rig, who, q, Mode::On);
    pushdown::force::ORACLE.with(|c| c.set(false));
    (out, strategy)
}

/// Every text that the records of `model` store in `field`: the spellings of its decimals.
fn stored_spellings(store: &Store, model: &str, field: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    store
        .backend
        .scan(model, &mut |_, f| {
            if let Some(J::String(s)) = f.get(field) {
                out.insert(s.clone());
            }
            Ok(true)
        })
        .unwrap();
    out
}

/// `got` as it compares with `want`. `min` and `max` of decimals are PostgreSQL's plain ones and
/// keep each value's own scale (D105 Q180, OR-48). Of equal values that are stored in two
/// spellings (`1.5` and `1.50`) the database returns one, and which one is its own business. So a
/// `min:dec` or `max:dec` that differs is taken as `want`'s only when both texts are stored
/// spellings of one number. Every other difference stays, a scale that no record has included.
fn tie_spelled(want: &Answer, mut got: Answer, stored: &BTreeSet<String>) -> Answer {
    fn number(x: &str) -> &str {
        if x.contains('.') {
            x.trim_end_matches('0').trim_end_matches('.')
        } else {
            x
        }
    }
    let (Ok(Value::Map(w)), Ok(Value::Map(g))) = (want, &mut got) else {
        return got;
    };
    let (Some(Value::List(wg)), Some(Value::List(gg))) = (w.get("groups"), g.get_mut("groups"))
    else {
        return got;
    };
    for (w, g) in wg.iter().zip(gg) {
        let (Value::Map(w), Value::Map(g)) = (w, g) else {
            continue;
        };
        let (Some(Value::Map(wm)), Some(Value::Map(gm))) =
            (w.get("measures"), g.get_mut("measures"))
        else {
            continue;
        };
        for name in ["min:dec", "max:dec"] {
            let (Some(Value::Text(w)), Some(Value::Text(g))) = (wm.get(name), gm.get_mut(name))
            else {
                continue;
            };
            if w != g
                && number(w) == number(g)
                && stored.contains(w.as_str())
                && stored.contains(g.as_str())
            {
                g.clone_from(w);
            }
        }
    }
    got
}

fn differs_db(rig: &Rig, who: &Principal, q: &Q) -> Option<(Answer, Answer)> {
    let (want, _) = call_db(rig, who, q, true);
    let (got, _) = call_db(rig, who, q, false);
    let stored = stored_spellings(&rig.store, &format!("{}_item", rig.p), "dec");
    let got = tie_spelled(&want, got, &stored);
    (want != got).then_some((want, got))
}

/// `per` generated queries for every principal under the collation `coll`: the database's rules
/// in SQL against the same rules in memory.
fn database_differential(rig: &Rig, coll: &CollName, seed: u64, per: usize) -> Tally {
    rig.d
        .query_pushdown()
        .set_text_rules(TextRules::Database(coll.clone()));
    let mut t = Tally::default();
    for (pi, (kind, who)) in principals().iter().enumerate() {
        let mut r = Rng(seed ^ ((pi as u64 + 1) * 0x9E37_79B9));
        for qi in 0..per {
            let q = gen_query(&mut r, &rig.ids);
            let (want, ws) = call_db(rig, who, &q, true);
            let (got, strategy) = call_db(rig, who, &q, false);
            t.queries += 1;
            match strategy {
                Some(Strategy::Push) => t.push += 1,
                Some(Strategy::Finish) => t.finish += 1,
                _ => t.oracle += 1,
            }
            assert!(
                ws.is_none() || ws == Some(Strategy::Oracle),
                "the forced call took {ws:?}"
            );
            match &want {
                Err(_) => t.errors += 1,
                Ok(Value::List(l)) => t.rows += l.len(),
                Ok(_) => {}
            }
            if want != got && t.failures.len() < 5 {
                let mut small = q.clone();
                'shrink: loop {
                    for c in smaller(&small) {
                        if differs_db(rig, who, &c).is_some() {
                            small = c;
                            continue 'shrink;
                        }
                    }
                    break;
                }
                let (w2, g2) = differs_db(rig, who, &small).unwrap_or((want.clone(), got.clone()));
                t.failures.push(format!(
                    "collation {coll}, seed {seed}, principal {kind}, query {qi}: {}.{} {:?}\n  shrunk to {}.{} {:?}\n  in memory: {}\n  in SQL:    {}",
                    q.model,
                    q.cmd,
                    q.input,
                    small.model,
                    small.cmd,
                    small.input,
                    short(&w2),
                    short(&g2)
                ));
            }
        }
    }
    rig.d.query_pushdown().set_text_rules(TextRules::Obop);
    t
}

#[test]
fn database_rules_differential() {
    // Under the database's text rules every strategy gives the database's answer: a pushed
    // query (the collation in SQL) and the oracle in memory (which asks the database for the
    // order and the matches of its strings) agree on rows, order, totals, groups and errors, for
    // every collation the server has. `default` is the database's own, the default of
    // `OBOP_QUERY_COLLATION`.
    let seed = env_num("OBOP_PUSHDOWN_SEED", 0x0D76_0010);
    let Some(rig) = pg_rig(seed) else { return };
    let per = env_num("OBOP_PUSHDOWN_DB_PER_PRINCIPAL", 250) as usize;
    let colls = database_collations(&rig);
    assert!(
        colls.iter().any(|c| c.as_str() == "default") && colls.iter().any(|c| c.as_str() == "C"),
        "{colls:?}"
    );
    let mut failures = Vec::new();
    for coll in &colls {
        let started = std::time::Instant::now();
        let t = database_differential(&rig, coll, seed, per);
        eprintln!(
            "database_rules_differential: collation {coll}, seed {seed}, {} queries ({per} per principal) in {:.1} s: push {}, finish {}, oracle {}; {} errors (equal on both paths), {} rows compared; {} differences",
            t.queries,
            started.elapsed().as_secs_f64(),
            t.push,
            t.finish,
            t.oracle,
            t.errors,
            t.rows,
            t.failures.len()
        );
        assert!(t.rows > 0 && t.push > t.queries / 2, "{coll}: {t:?}");
        failures.extend(t.failures);
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

#[test]
fn the_database_rules_are_not_obop_rules() {
    let _turn = COUNTERS.lock().unwrap_or_else(|e| e.into_inner());
    // The two rules differ where the collations differ: obop's own order is ICU at primary
    // strength with numeric digit runs, ties broken by bytes ("Item 1" < "item 2" < "item 10");
    // under "C" it is byte order ("Item 1" < "item 10" < "item 2"). Shadow mode answers with
    // obop's rules and counts the database's answer as different: it measures the change, it
    // does not decide the answer.
    let Some(rig) = pg_rig(0x0D76_0011) else {
        return;
    };
    let admin = &principals()[0].1;
    let words = [
        "item 10", "item 2", "Item 1", "apple", "Apple", "_x", "Zebra",
    ];
    let ops: Vec<Op> = words
        .iter()
        .enumerate()
        .map(|(i, w)| Op::Insert {
            model: format!("{}_c5", rig.p),
            id: format!("zz{i}"),
            fields: [("label".to_string(), J::String((*w).to_string()))]
                .into_iter()
                .collect(),
        })
        .collect();
    rig.store.backend.apply(&ops).unwrap();
    let mut input = BTreeMap::new();
    input.insert(
        "filter".into(),
        Value::List(vec![obj(vec![
            ("field", t("id")),
            ("op", t("in")),
            (
                "value",
                Value::List((0..words.len()).map(|i| t(&format!("zz{i}"))).collect()),
            ),
        ])]),
    );
    input.insert(
        "order".into(),
        Value::List(vec![obj(vec![("field", t("label")), ("dir", t("asc"))])]),
    );
    let q = Q {
        model: "c5",
        cmd: "list",
        input,
        supported: true,
    };
    let labels = |a: &Answer| -> Vec<String> {
        match a {
            Ok(Value::List(rows)) => rows
                .iter()
                .map(|r| match r {
                    Value::Map(m) => match m.get("label") {
                        Some(Value::Text(s)) => s.clone(),
                        _ => String::new(),
                    },
                    _ => String::new(),
                })
                .collect(),
            other => panic!("{other:?}"),
        }
    };
    let (own, _) = call(&rig, admin, &q, Mode::Off);
    assert_eq!(
        labels(&own),
        [
            "_x", "Apple", "apple", "Item 1", "item 2", "item 10", "Zebra"
        ]
    );
    rig.d
        .query_pushdown()
        .set_text_rules(TextRules::Database(CollName::new("C").unwrap()));
    let (bytes, s) = call_db(&rig, admin, &q, false);
    assert_eq!(s, Some(Strategy::Push));
    assert_eq!(
        labels(&bytes),
        [
            "Apple", "Item 1", "Zebra", "_x", "apple", "item 10", "item 2"
        ]
    );
    let (in_memory, s) = call_db(&rig, admin, &q, true);
    assert_eq!(s, Some(Strategy::Oracle));
    assert_eq!(
        in_memory, bytes,
        "the oracle follows the database's rules too"
    );
    let before = pushdown::metrics();
    let (shadowed, _) = call(&rig, admin, &q, Mode::Shadow);
    assert_eq!(shadowed, own, "shadow mode answers with obop's rules");
    let after = pushdown::metrics();
    assert!(
        after.shadow_different > before.shadow_different,
        "{before:?} {after:?}"
    );
    // The rows of a computed model (`list_rows`, `search_rows`) are in memory too, and follow
    // the database's rules when the switch is on, as the generated reads do; off, obop's own.
    let def = rig.d.model_def(&format!("{}_c5", rig.p)).unwrap();
    let rows = rig.store.backend.list(def.name).unwrap();
    let mut with_caller = q.input.clone();
    with_caller.insert("_caller".into(), t("root"));
    let from_rows = |mode: Mode| -> Vec<String> {
        rig.d.query_pushdown().set_mode(mode);
        let out = rig.d.list_rows(
            &rig.store,
            &def,
            &Value::Map(with_caller.clone()),
            rows.clone(),
        );
        rig.d.query_pushdown().set_mode(Mode::Off);
        out.unwrap()
            .iter()
            .map(|r| match r {
                Value::Map(m) => match m.get("label") {
                    Some(Value::Text(s)) => s.clone(),
                    _ => String::new(),
                },
                _ => String::new(),
            })
            .collect()
    };
    assert_eq!(
        from_rows(Mode::On),
        [
            "Apple", "Item 1", "Zebra", "_x", "apple", "item 10", "item 2"
        ],
        "list_rows under the database's byte order"
    );
    assert_eq!(
        from_rows(Mode::Off),
        [
            "_x", "Apple", "apple", "Item 1", "item 2", "item 10", "Zebra"
        ],
        "list_rows with the switch off keeps obop's own order"
    );
    let mut search = with_caller.clone();
    search.insert("limit".into(), Value::Int(3));
    rig.d.query_pushdown().set_mode(Mode::On);
    let found = rig
        .d
        .search_rows(&rig.store, &def, &Value::Map(search), rows.clone());
    rig.d.query_pushdown().set_mode(Mode::Off);
    let Ok(Value::Map(found)) = found else {
        panic!("search_rows: {found:?}");
    };
    let Some(Value::List(page)) = found.get("rows") else {
        panic!("no rows: {found:?}");
    };
    let page: Vec<_> = page
        .iter()
        .map(|r| match r {
            Value::Map(m) => m.get("label").cloned(),
            _ => None,
        })
        .collect();
    assert_eq!(
        page,
        [t("Apple"), t("Item 1"), t("Zebra")].map(Some),
        "search_rows pages under the database's byte order"
    );
    // A collation the database does not have: obop's own rules, counted; strict, an error.
    rig.d.query_pushdown().set_text_rules(TextRules::Database(
        CollName::new("no_such_collation_x7").unwrap(),
    ));
    rig.d.query_pushdown().set_strict(false);
    let before = pushdown::metrics();
    let (fallback, s) = call_db(&rig, admin, &q, false);
    assert_eq!(s, Some(Strategy::Oracle));
    assert_eq!(fallback, own);
    assert!(pushdown::metrics().collation_missing > before.collation_missing);
    rig.d.query_pushdown().set_strict(true);
    let (strict, _) = call_db(&rig, admin, &q, false);
    assert!(
        matches!(&strict, Err(e) if e.contains("no_such_collation_x7")),
        "{strict:?}"
    );
    rig.d.query_pushdown().set_text_rules(TextRules::Obop);
}

// ---- D104 Q6a: the typed layout through the commands ----------------------------------------

use obop_storage::typed::{EnumDef, IdDefault, IdType, PgType, TypedField, TypedSpec};

/// A typed model of the columns given, readable by every principal that holds `U` and `MGR`.
fn typed_def(
    p: &str,
    name: &str,
    id_type: IdType,
    id_default: IdDefault,
    cols: Vec<(F, PgType)>,
    enums: Vec<EnumDef>,
    access: Access,
) -> ModelDef {
    let fields: Vec<F> = cols.iter().map(|(f, _)| f.clone()).collect();
    let typed: Vec<TypedField> = cols
        .iter()
        .map(|(f, ty)| TypedField::new(f.name, ty.clone()))
        .collect();
    let mut def = model(p, name, U, fields, access);
    let spec = TypedSpec::new(def.name, id_type, id_default, typed, enums).expect("a typed spec");
    def.ext.typed = Some(obop_registry::TypedDecl(Arc::new(spec)));
    def
}

fn see_all_access() -> Access {
    Access {
        see_all: vec![MGR],
        ..Access::default()
    }
}

fn fresh_prefix() -> String {
    format!("pd{}", &uuid::Uuid::now_v7().simple().to_string()[24..])
}

/// A rig over the models given; the records are made by the test.
fn small_rig(
    store: Store,
    db: Option<obop_storage::testing::TestDb>,
    p: String,
    models: Vec<ModelDef>,
) -> Rig {
    let m = Module {
        id: p.clone(),
        name: "Typed".into(),
        models,
        ..Module::default()
    };
    let v = obop_registry::check_module(&m);
    assert!(v.is_empty(), "{v:?}");
    let d = Arc::new(Dispatcher::new());
    d.register_crud(&m, &store);
    d.query_pushdown().set_strict(true);
    d.query_pushdown().set_text_rules(TextRules::Obop);
    Rig {
        d,
        p,
        ids: Ids {
            project: vec![],
            item: vec![],
            chain: vec![],
            link: vec![],
        },
        store,
        _db: db,
    }
}

fn run(rig: &Rig, who: &Principal, cmd: &str, input: Value) -> Result<Value, String> {
    rig.d
        .call(
            Surface::Rest,
            who,
            &mut Vault::new(),
            &format!("{}_{cmd}", rig.p),
            &input,
        )
        .map(|r| r.value)
        .map_err(|e| format!("{e:?}"))
}

fn admin_who() -> Principal {
    Principal::user("root", &[U, MGR, PROJ, ADMIN_GROUP])
}

fn id_text(v: &Value) -> String {
    match v {
        Value::Map(m) => match m.get("id") {
            Some(Value::Text(t)) => t.clone(),
            other => panic!("no id in {other:?}"),
        },
        other => panic!("not a record: {other:?}"),
    }
}

/// The stores a test of the commands runs on: memory, SQLite and, when it is set, PostgreSQL.
fn each_store() -> Vec<(
    String,
    Store,
    Option<obop_storage::testing::TestDb>,
    Option<obop_storage::testing::TempPath>,
)> {
    let mut out = vec![(
        "memory".to_string(),
        Store::open("memory:").unwrap(),
        None,
        None,
    )];
    let path = obop_storage::testing::TempPath::new("typed-cmd");
    out.push((
        "sqlite".to_string(),
        Store::open(&path.url()).unwrap(),
        None,
        Some(path),
    ));
    if let Some(db) = obop_storage::testing::TestDb::new() {
        out.push((
            "postgres".to_string(),
            Store::open(db.url()).unwrap(),
            Some(db),
            None,
        ));
    }
    out
}

/// A key that draws from a sequence gives every create its own value on every backend: two
/// creates, a bulk create of several rows, and creates at the same moment.
#[test]
fn a_drawn_integer_key_never_repeats() {
    for (name, store, db, _keep) in each_store() {
        let p = fresh_prefix();
        let def = typed_def(
            &p,
            "seq",
            IdType::BigInt,
            IdDefault::Sequence,
            vec![(f("name"), PgType::Text)],
            vec![],
            see_all_access(),
        );
        let rig = small_rig(store, db, p, vec![def]);
        let who = admin_who();
        let row = |n: &str| obj(vec![("name", t(n))]);
        let a = id_text(&run(&rig, &who, "seq.create", row("a")).unwrap());
        let b = id_text(&run(&rig, &who, "seq.create", row("b")).unwrap());
        assert_ne!(a, b, "{name}");
        let rows = Value::List(vec![row("c"), row("d"), row("e")]);
        run(&rig, &who, "seq.bulk_create", obj(vec![("rows", rows)]))
            .unwrap_or_else(|e| panic!("{name}: a bulk create of three rows: {e}"));
        std::thread::scope(|s| {
            for k in 0..4 {
                let (rig, who, name) = (&rig, &who, &name);
                s.spawn(move || {
                    for i in 0..10 {
                        run(rig, who, "seq.create", row(&format!("t{k}-{i}")))
                            .unwrap_or_else(|e| panic!("{name}: a create at the same moment: {e}"));
                    }
                });
            }
        });
        let all = rig.store.backend.list(&format!("{}_seq", rig.p)).unwrap();
        assert_eq!(all.len(), 2 + 3 + 40, "{name}");
        let mut ids: Vec<i64> = all.iter().map(|(i, _)| i.parse().unwrap()).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 45, "{name}: every id is its own");
    }
}

/// A uniqueness rule holds on the value the column holds: four spellings of one uuid are one
/// value, on every backend.
#[test]
fn a_unique_field_holds_one_spelling_of_a_value() {
    for (name, store, db, _keep) in each_store() {
        let p = fresh_prefix();
        let def = typed_def(
            &p,
            "thing",
            IdType::Text,
            IdDefault::None,
            vec![(f("code").unique(), PgType::Uuid)],
            vec![],
            see_all_access(),
        );
        let rig = small_rig(store, db, p, vec![def]);
        let who = admin_who();
        let make = |code: &str| run(&rig, &who, "thing.create", obj(vec![("code", t(code))]));
        make("a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11").unwrap();
        for other in [
            "A0EEBC99-9C0B-4EF8-BB6D-6BB9BD380A11",
            "{a0eebc99-9c0b4ef8-bb6d6bb9-bd380a11}",
            "a0eebc999c0b4ef8bb6d6bb9bd380a11",
        ] {
            let e = make(other).expect_err(&format!("{name}: {other} is the same uuid"));
            assert!(e.contains("must be unique"), "{name}: {e}");
        }
        make("b0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11").unwrap();
        let n = rig.store.backend.list(&format!("{}_thing", rig.p)).unwrap();
        assert_eq!(n.len(), 2, "{name}");
        for (_, r) in &n {
            let code = r["code"].as_str().unwrap();
            assert_eq!(code, code.to_lowercase(), "{name}: held in lower case");
        }
    }
}

/// A filter on a `uuid` column or a `uuid` key reads any spelling of the uuid, as the database
/// does, on every path and every backend.
#[test]
fn a_filter_on_a_uuid_reads_any_spelling() {
    for (name, store, db, _keep) in each_store() {
        let p = fresh_prefix();
        let def = typed_def(
            &p,
            "thing",
            IdType::Uuid,
            IdDefault::None,
            vec![(f("code"), PgType::Uuid)],
            vec![],
            see_all_access(),
        );
        let rig = small_rig(store, db, p, vec![def]);
        let who = admin_who();
        let one = "a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11";
        let two = "b0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11";
        let a = id_text(&run(&rig, &who, "thing.create", obj(vec![("code", t(one))])).unwrap());
        run(&rig, &who, "thing.create", obj(vec![("code", t(two))])).unwrap();
        for spelling in [
            one.to_string(),
            one.to_uppercase(),
            format!("{{{}}}", one.replace('-', "")),
        ] {
            for (field, value) in [("code", spelling.clone()), ("id", a.to_uppercase())] {
                let mut input = BTreeMap::new();
                input.insert(
                    "filter".to_string(),
                    Value::List(vec![obj(vec![
                        ("field", t(field)),
                        ("op", t("eq")),
                        ("value", t(&value)),
                    ])]),
                );
                let q = Q {
                    model: "thing",
                    cmd: "list",
                    input,
                    supported: true,
                };
                let (want, _) = call(&rig, &who, &q, Mode::Off);
                let (got, _) = call(&rig, &who, &q, Mode::On);
                assert_eq!(want, got, "{name}: {field} = {value}");
                assert_eq!(
                    ids_of(&want).len(),
                    1,
                    "{name}: {field} = {value}: {want:?}"
                );
            }
        }
    }
}

/// A reference to a typed key is stored as the key is, so a pushed row rule that follows it
/// sees what the gate sees: another spelling of the id is refused, not stored.
#[test]
fn a_reference_to_a_typed_key_is_stored_as_the_key_is() {
    for (name, store, db, _keep) in each_store() {
        let p = fresh_prefix();
        let parent = typed_def(
            &p,
            "par",
            IdType::Uuid,
            IdDefault::None,
            vec![(f("owner"), PgType::Text)],
            vec![],
            Access {
                own: Some("owner"),
                see_all: vec![MGR],
                ..Access::default()
            },
        );
        // A text column holds the reference: the default of a ref field.
        let kid = typed_def(
            &p,
            "kid",
            IdType::Uuid,
            IdDefault::None,
            vec![
                (f("label"), PgType::Text),
                (f("up").reference(&format!("{p}_par")), PgType::Text),
            ],
            vec![],
            Access {
                via: Some("up"),
                see_all: vec![MGR],
                ..Access::default()
            },
        );
        let rig = small_rig(store, db, p.clone(), vec![parent, kid]);
        let parent_id = "a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11".to_string();
        rig.store
            .backend
            .apply(&[Op::Insert {
                model: format!("{p}_par"),
                id: parent_id.clone(),
                fields: [("owner".to_string(), J::String("ann".into()))]
                    .into_iter()
                    .collect(),
            }])
            .unwrap();
        let who = admin_who();
        let make = |label: &str, up: &str| {
            run(
                &rig,
                &who,
                "kid.create",
                obj(vec![("label", t(label)), ("up", t(up))]),
            )
        };
        make("lower", &parent_id).unwrap();
        let e = make("upper", &parent_id.to_uppercase())
            .expect_err(&format!("{name}: another spelling of the id"));
        assert!(e.contains("canonical form"), "{name}: {e}");
        // The principal that owns the parent sees the child on both paths.
        let ann = &principals()[2].1;
        let q = Q {
            model: "kid",
            cmd: "list",
            input: BTreeMap::new(),
            supported: true,
        };
        let (want, _) = call(&rig, ann, &q, Mode::Off);
        let (got, _) = call(&rig, ann, &q, Mode::On);
        assert_eq!(want, got, "{name}");
        assert_eq!(ids_of(&want).len(), 1, "{name}: {want:?}");
    }
}

/// A `numeric` field, a uuid and an enum can be filtered and ordered by a pushed query, and the answer is the oracle's: every
/// (kind, column) pair the install gate accepts has a column expression for the slot of its kind.
#[test]
fn every_accepted_column_type_can_be_filtered_and_ordered() {
    let Some(db) = obop_storage::testing::TestDb::new() else {
        eprintln!("OBOP_TEST_POSTGRES_URL is not set: the column type test is skipped");
        return;
    };
    let store = Store::open(db.url()).unwrap();
    let p = fresh_prefix();
    let n = |d: &str| format!("{p}_{d}");
    let enums = vec![EnumDef {
        name: "level".into(),
        labels: vec!["low".into(), "mid".into(), "high".into()],
    }];
    let uuids = [
        json("\"a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11\""),
        json("\"00000000-0000-4000-8000-000000000001\""),
        json("\"ffffffff-ffff-4fff-8fff-ffffffffffff\""),
    ];
    let levels = [json("\"mid\""), json("\"low\""), json("\"high\"")];
    let cols: Vec<(F, PgType, [J; 3])> = vec![
        (
            f("c_text"),
            PgType::Text,
            [json("\"b\""), json("\"a\""), json("\"B\"")],
        ),
        (f("c_uuid"), PgType::Uuid, uuids.clone()),
        (
            f("c_num").kind(FieldKind::Numeric),
            PgType::Numeric,
            [json("\"1.50\""), json("\"2\""), json("\"10\"")],
        ),
        (
            f("c_ref_uuid").reference(&n("combo")),
            PgType::Uuid,
            uuids.clone(),
        ),
        (
            f("c_small").kind(FieldKind::Number),
            PgType::SmallInt,
            [json("5"), json("-3"), json("100")],
        ),
        (
            f("c_int").kind(FieldKind::Money),
            PgType::Integer,
            [json("5"), json("-3"), json("100")],
        ),
        (
            f("c_big").kind(FieldKind::Number),
            PgType::BigInt,
            [json("5"), json("-3"), json("100")],
        ),
        (
            f("c_date").kind(FieldKind::Date),
            PgType::Date,
            [
                json("\"2024-02-29\""),
                json("\"1999-12-31\""),
                json("\"2026-04-01\""),
            ],
        ),
        (
            f("c_at").kind(FieldKind::Datetime),
            PgType::Timestamptz,
            [
                json("\"2026-04-01T08:00:00.000000Z\""),
                json("\"1970-01-01T00:00:00.000000Z\""),
                json("\"2026-04-01T08:00:00.000001Z\""),
            ],
        ),
        (
            f("c_bool").kind(FieldKind::Bool),
            PgType::Boolean,
            [json("true"), json("false"), json("true")],
        ),
        (
            f("c_dec").kind(FieldKind::Decimal {
                precision: 10,
                scale: 2,
                round: None,
            }),
            PgType::NumericPs {
                precision: 10,
                scale: 2,
            },
            [json("\"1.50\""), json("\"-3.25\""), json("\"100.00\"")],
        ),
        (
            f("c_sel_text").select(&["low", "mid", "high"]),
            PgType::Text,
            levels.clone(),
        ),
        (
            f("c_sel_enum").select(&["low", "mid", "high"]),
            PgType::Enum("level".into()),
            levels.clone(),
        ),
    ];
    let def = typed_def(
        &p,
        "combo",
        IdType::BigInt,
        IdDefault::Sequence,
        cols.iter()
            .map(|(f, ty, _)| (f.clone(), ty.clone()))
            .collect(),
        enums,
        see_all_access(),
    );
    let rig = small_rig(store, Some(db), p.clone(), vec![def]);
    let ops: Vec<Op> = (0..3)
        .map(|i| Op::Insert {
            model: n("combo"),
            id: (i + 1).to_string(),
            fields: cols
                .iter()
                .map(|(f, _, v)| (f.name.to_string(), v[i].clone()))
                .collect(),
        })
        .collect();
    rig.store.backend.apply(&ops).unwrap();
    let who = principals()[1].1.clone();
    let mut pushed = 0;
    for (field, ty, vals) in &cols {
        let name = field.name;
        let v0 = Value::from_json(&vals[0]);
        let v1 = Value::from_json(&vals[1]);
        let one = |key: &str, v: Value| {
            let mut m = BTreeMap::new();
            m.insert(key.to_string(), v);
            m
        };
        let filter = |op: &str, v: Value| {
            one(
                "filter",
                Value::List(vec![obj(vec![
                    ("field", t(name)),
                    ("op", t(op)),
                    ("value", v),
                ])]),
            )
        };
        let mut cases = vec![
            filter("eq", v0.clone()),
            filter("ne", v0.clone()),
            filter("in", Value::List(vec![v0.clone(), v1.clone()])),
            filter("is_null", Value::Bool(true)),
        ];
        if !matches!(field.kind, FieldKind::Bool | FieldKind::Ref(_)) {
            cases.push(filter("gte", v1.clone()));
            cases.push(filter("lt", v0.clone()));
        }
        if matches!(field.kind, FieldKind::Text | FieldKind::LongText) {
            cases.push(filter("contains", t("1")));
            cases.push(filter("contains", t("A")));
        }
        for dir in ["asc", "desc"] {
            cases.push(one(
                "order",
                Value::List(vec![obj(vec![("field", t(name)), ("dir", t(dir))])]),
            ));
        }
        for input in cases {
            let q = Q {
                model: "combo",
                cmd: "search",
                input,
                supported: true,
            };
            let (want, _) = call(&rig, &who, &q, Mode::Off);
            let (got, strategy) = call(&rig, &who, &q, Mode::On);
            assert_eq!(want, got, "{name} ({}): {:?}", ty.sql(), q.input);
            if want.is_ok() {
                assert_eq!(
                    strategy,
                    Some(Strategy::Push),
                    "{name} ({}): {:?}",
                    ty.sql(),
                    q.input
                );
                pushed += 1;
            }
        }
    }
    assert!(pushed > 60, "{pushed}");
}

/// A typed table that cannot be had is an error that refuses the install or the update before
/// anything is registered: the table of a changed declaration (`layout_drift`) is the case a
/// package update brings.
#[test]
fn a_typed_table_that_cannot_be_had_is_an_error_not_a_panic() {
    let Some(db) = obop_storage::testing::TestDb::new() else {
        eprintln!("OBOP_TEST_POSTGRES_URL is not set: the layout error test is skipped");
        return;
    };
    let store = Store::open(db.url()).unwrap();
    let p = fresh_prefix();
    let one = |extra: bool| {
        let mut cols = vec![(f("name"), PgType::Text)];
        if extra {
            cols.push((f("more"), PgType::Text));
        }
        let def = typed_def(
            &p,
            "thing",
            IdType::Uuid,
            IdDefault::None,
            cols,
            vec![],
            see_all_access(),
        );
        Module {
            id: p.clone(),
            name: "Typed".into(),
            models: vec![def],
            ..Module::default()
        }
    };
    let d = Dispatcher::new();
    d.prepare_layouts(&one(false), &store).expect("the first");
    d.register_crud(&one(false), &store);
    // The same model with one more column: the table of the first declaration is there.
    let d2 = Dispatcher::new();
    let e = d2
        .prepare_layouts(&one(true), &store)
        .expect_err("a changed declaration");
    assert!(
        e.contains("layout_drift") && e.contains("is not served"),
        "{e}"
    );
    // Nothing of it is registered.
    let r = d2.call(
        Surface::Rest,
        &admin_who(),
        &mut Vault::new(),
        &format!("{p}_thing.create"),
        &obj(vec![("name", t("x"))]),
    );
    assert!(r.is_err(), "the changed model is not registered");
    drop(db);
}
