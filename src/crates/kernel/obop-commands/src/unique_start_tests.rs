//! The unique indexes at start (D57, docs/ISSUES.md M8): a start asks the database for the indexes
//! it lacks only, and says in one line which it could not make.
//!
//! On PostgreSQL `CREATE UNIQUE INDEX IF NOT EXISTS` needs the ownership of `obop_record` even when
//! the index is there, so a serving role that does not own the table printed one warning per rule
//! at every start although nothing was missing (142 lines in one start), and real errors drowned.
//!
//! * `two_missing_indexes_that_cannot_be_made_are_one_line_naming_2` (SQLite, always): two rules
//!   whose index the data refuses (it holds duplicates) and one that is made: exactly one line.
//! * `a_serving_role_that_does_not_own_the_table_starts_quietly_when_the_indexes_exist`
//!   (PostgreSQL, when `OBOP_TEST_POSTGRES_URL` is set): the owner makes the indexes; a role that
//!   only has the grants starts with no warning; with two indexes dropped it prints one line that
//!   names 2 and the owner; the owner's next start makes them again.

use crate::engine::seq::warnings_of;
use crate::unique_bench::{U, f};
use crate::{Dispatcher, Store};
use obop_registry::{ModelDef, Module, intern};
use obop_storage::Backend;
use serde_json::json;

/// `<p>_item`: `code` unique; `slot` unique within `scope`; `tag` unique within `scope`.
fn module(p: &str) -> Module {
    let model = ModelDef {
        name: intern(&format!("{p}_item")),
        description: "d",
        read_group: U,
        write_group: U,
        access: None,
        fields: vec![
            f("code").unique(),
            f("slot").unique_with(&["scope"]),
            f("tag").unique_with(&["scope"]),
            f("scope"),
        ],
        commands: vec![],
        ext: Default::default(),
    };
    Module {
        id: p.into(),
        name: "Items".into(),
        models: vec![model],
        ..Module::default()
    }
}

/// Register `module` on a new dispatcher over `store`, as a start does, and return the warnings it
/// printed.
fn start(store: &Store, module: &Module) -> Vec<String> {
    let ((), lines) = warnings_of(|| Dispatcher::new().register_crud(module, store));
    lines
}

fn ours(b: &dyn Backend, p: &str) -> Vec<String> {
    b.unique_indexes()
        .unwrap()
        .into_iter()
        .filter(|n| n.starts_with(&format!("obop_uq_{p}_item_")))
        .collect()
}

#[test]
fn two_missing_indexes_that_cannot_be_made_are_one_line_naming_2() {
    let path = obop_storage::testing::TempPath::new("uq-start");
    let store = Store::open(&path.url()).unwrap();
    let b = store.backend();
    // Rows written past the commands: two rules are already broken, so their index is refused.
    let row = |code: &str, slot: &str, tag: &str| {
        json!({"code": code, "slot": slot, "tag": tag, "scope": "s"})
            .as_object()
            .cloned()
            .unwrap()
    };
    b.insert("us_item", "r1", &row("dup", "same", "t1"))
        .unwrap();
    b.insert("us_item", "r2", &row("dup", "same", "t2"))
        .unwrap();
    let lines = start(&store, &module("us"));
    assert_eq!(
        lines.len(),
        1,
        "one summary line, not one per rule: {lines:#?}"
    );
    let line = &lines[0];
    assert!(line.starts_with("warning: 2 unique indexes"), "{line}");
    assert!(
        line.contains("us_item.code") && line.contains("us_item.slot"),
        "{line}"
    );
    assert!(!line.contains("us_item.tag"), "that one was made: {line}");
    assert!(line.contains("still checked on every write"), "{line}");
    // The index that could be made is there; the two refused are not.
    assert_eq!(
        ours(&*b, "us"),
        vec!["obop_uq_us_item_tag_scope".to_string()]
    );
}

#[test]
fn a_serving_role_that_does_not_own_the_table_starts_quietly_when_the_indexes_exist() {
    let Some(mut db) = obop_storage::testing::TestDb::new() else {
        return;
    };
    let p = "rs";
    let m = module(p);
    // The owner's start makes the three indexes and says nothing.
    let owner = Store::open(db.url()).unwrap();
    assert_eq!(start(&owner, &m), Vec::<String>::new());
    assert_eq!(ours(&*owner.backend(), p).len(), 3);
    // A serving role with the grants of a serving role, which does not own `obop_record`.
    let url = db
        .role("serving", "NOSUPERUSER NOCREATEDB NOCREATEROLE")
        .unwrap();
    let role = db.role_name("serving");
    db.connect()
        .batch_execute(&format!(
            "GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA public TO {role}"
        ))
        .unwrap();
    let serving = Store::over(
        obop_storage::open_options(
            &url,
            &obop_storage::OpenOptions {
                pool: None,
                ddl: obop_storage::Ddl::Never,
            },
        )
        .unwrap(),
    );
    // Every index exists: no warning at all.
    assert_eq!(start(&serving, &m), Vec::<String>::new());
    // Two are gone: one line that names 2 and says who can make them.
    let ob = owner.backend();
    ob.drop_unique_index("obop_uq_rs_item_code").unwrap();
    ob.drop_unique_index("obop_uq_rs_item_slot_scope").unwrap();
    let lines = start(&serving, &m);
    assert_eq!(lines.len(), 1, "{lines:#?}");
    let line = &lines[0];
    assert!(line.starts_with("warning: 2 unique indexes"), "{line}");
    assert!(
        line.contains("rs_item.code") && line.contains("rs_item.slot"),
        "{line}"
    );
    assert!(line.contains("owner"), "{line}");
    // The serving role made nothing; the owner's next start makes them again.
    assert_eq!(ours(&*ob, p).len(), 1);
    assert_eq!(start(&owner, &m), Vec::<String>::new());
    assert_eq!(ours(&*ob, p).len(), 3);
    assert_eq!(start(&serving, &m), Vec::<String>::new());
}

/// The line stays one line however many rules are missing: it names the first ten rules and the
/// first three distinct reasons and counts the rest; nothing missing is no line.
#[test]
fn the_line_names_ten_rules_and_three_reasons_and_counts_the_rest() {
    use crate::engine::seq::missing_indexes_line;
    assert_eq!(missing_indexes_line("m", &[]), None);
    let refused: Vec<(String, String)> = (0..12)
        .map(|i| (format!("m_item.f{i}"), format!("reason {}", i % 4)))
        .collect();
    let line = missing_indexes_line("m", &refused).unwrap();
    assert!(!line.contains('\n'), "{line}");
    assert!(
        line.starts_with("warning: 12 unique indexes of module m could not be made (m_item.f0, "),
        "{line}"
    );
    assert!(line.contains("m_item.f9 and 2 more)"), "{line}");
    assert!(!line.contains("m_item.f10"), "{line}");
    assert!(
        line.contains("reason 0; reason 1; reason 2 and 1 other reasons."),
        "{line}"
    );
    assert!(line.contains("OBOP_DATABASE_URL"), "{line}");
}
