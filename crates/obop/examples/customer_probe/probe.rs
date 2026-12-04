//! A small native module for the tests of D98 C2: one model, one custom command, groups of its own
//! namespace. It is written as a customer's crate would write it: against `obop-native`, the
//! registry and the command crate only. The example binary (`main.rs`) and the integration test
//! `tests/native_build.rs` both include this file, so that the same module is tested in-process and
//! through a real process of a customer's binary.

use obop_commands::Value;
use obop_native::{Ctx, EraseTx, ModuleMigration, NATIVE_API_VERSION, NativeModule, PersonTable};
use obop_registry::{CommandDef, FieldDef, ModelDef, Module, ModuleMeta};
use obop_types::DataClass;
use std::collections::BTreeMap;

/// What the probe says about erasing a person from its `note` table (D99 Decision 16). The key is
/// the title.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[allow(dead_code)]
pub enum EraseMode {
    /// Keeps no person's rows.
    No,
    /// `note` is deleted by obop.
    Delete,
    /// `note` is erased by the module's own code, which blanks the title.
    Hook,
    /// The module's code deletes the rows and then fails.
    HookFails,
    /// Says it holds personal data and declares no table.
    NoTables,
}

pub struct Probe {
    pub id: &'static str,
    pub noun: &'static str,
    pub reader: &'static str,
    pub writer: &'static str,
    pub meta: ModuleMeta,
    pub api: u32,
    /// Leave the model unregistered in `register` (a module that forgets its models).
    pub forget_register: bool,
    /// Declare SQL of its own (D99, S1): the module then needs PostgreSQL and the module login.
    pub sql: bool,
    /// The SQL migration steps it lists (D99, S2).
    pub migrations: Vec<ModuleMigration>,
    /// Declare a btree index (D78) on the title, so that the model owns an `obop_ix_` index.
    pub indexed: bool,
    /// What it says about erasing a person (D99 Decision 16).
    pub erase: EraseMode,
}

/// The two steps of the probe: a table and a row, then a column. The example binary and
/// `tests/native_build.rs` use it; `tests/native_build_hooks.rs` includes this file and does not.
#[allow(dead_code)]
pub fn probe_steps() -> Vec<ModuleMigration> {
    vec![
        ModuleMigration::sql(
            "create the note table",
            "CREATE TABLE {schema}.note (id bigserial PRIMARY KEY, title text NOT NULL);\nINSERT INTO {schema}.note (title) VALUES ('first');",
        )
        .tables(&["note"]),
        ModuleMigration::sql(
            "add a pinned flag",
            "ALTER TABLE {schema}.note ADD COLUMN pinned boolean NOT NULL DEFAULT false;",
        )
        .tables(&["note"]),
    ]
}

impl Probe {
    pub fn new() -> Self {
        Self {
            id: "probe",
            noun: "probe_note",
            reader: "probe.reader",
            writer: "probe.writer",
            meta: ModuleMeta::customer(
                "Example Customer AB",
                "LicenseRef-Example-Customer",
                "A probe module of an example customer build",
            )
            .with_version("0.3.1"),
            api: NATIVE_API_VERSION,
            forget_register: false,
            sql: false,
            migrations: Vec::new(),
            indexed: false,
            erase: EraseMode::No,
        }
    }

    fn def(&self) -> ModelDef {
        let field = |name, description| {
            FieldDef::new(name, description, DataClass::None, false, self.reader)
        };
        ModelDef {
            name: self.noun,
            description: "A note of the probe module",
            read_group: self.reader,
            write_group: self.writer,
            access: None,
            fields: vec![
                field("title", "The title of the note").required(),
                // A unique field, so the model owns a unique index (`obop_uq_...`): the operator
                // command that lists orphaned indexes must know the customer's module.
                field("code", "A short code of the note, unique when set").unique(),
                // The input and the answer of `shout`: a command answers only with fields that its
                // model declares, as `pos_opening.propose` does.
                field("text", "Input of shout: the text to answer in capitals"),
                field("shouted", "Answer of shout: the text in capitals"),
            ],
            commands: vec![{
                let mut c = CommandDef::new(
                    "shout",
                    "Answer the given text in capitals (a custom command of a native module)",
                    self.reader,
                );
                c.whole_model = true;
                c
            }],
            ext: obop_registry::ModelExt {
                indexes: if self.indexed {
                    vec![obop_registry::IndexDef {
                        cols: vec![("title", false)],
                        kind: obop_registry::IndexKind::Btree,
                        filter: Vec::new(),
                    }]
                } else {
                    Vec::new()
                },
                ..Default::default()
            },
        }
    }
}

impl NativeModule for Probe {
    fn native_api(&self) -> u32 {
        self.api
    }

    fn module(&self) -> Module {
        Module {
            id: self.id.into(),
            name: "Probe".into(),
            description: "A probe module of an example customer build".into(),
            models: vec![self.def()],
            meta: self.meta.clone(),
            ..Module::default()
        }
    }

    fn declares_sql(&self) -> bool {
        self.sql
    }

    fn migrations(&self) -> Vec<ModuleMigration> {
        self.migrations.clone()
    }

    fn holds_personal_data(&self) -> bool {
        self.erase != EraseMode::No
    }

    fn person_tables(&self) -> Vec<PersonTable> {
        match self.erase {
            EraseMode::No | EraseMode::NoTables => Vec::new(),
            EraseMode::Delete => vec![PersonTable::delete_rows("note", &["title"])],
            EraseMode::Hook | EraseMode::HookFails => vec![PersonTable::hook_rows(
                "note",
                &["title"],
                "anonymise in place: the title is blanked",
            )],
        }
    }

    fn erase_sql(&self, tx: &mut EraseTx<'_>, _table: &str) -> Result<u64, String> {
        let who = tx.subject().to_string();
        if tx.dry_run() {
            let rows = tx.query(
                "SELECT count(*)::bigint FROM note WHERE title = $1",
                &[&who],
            )?;
            return Ok(rows[0].get::<_, i64>(0) as u64);
        }
        if self.erase == EraseMode::HookFails {
            tx.execute("DELETE FROM note WHERE title = $1", &[&who])?;
            return Err("the module refused to finish".into());
        }
        tx.execute("UPDATE note SET title = 'erased' WHERE title = $1", &[&who])
    }

    fn register(&self, ctx: &Ctx) {
        if self.forget_register {
            return;
        }
        let m = self.module();
        ctx.dispatcher.register_crud(&m, &ctx.store);
        ctx.dispatcher.register(
            &m,
            self.noun,
            "shout",
            Box::new(|input| {
                let text = match input {
                    Value::Map(map) => match map.get("text") {
                        Some(Value::Text(t)) => t.clone(),
                        _ => String::new(),
                    },
                    _ => String::new(),
                };
                Ok(Value::map([("shouted", Value::text(&text.to_uppercase()))]))
            }),
        );
    }

    fn seed_demo(&self, ctx: &Ctx) {
        let fields: BTreeMap<String, Value> =
            [("title".to_string(), Value::text("A note from the probe"))].into();
        ctx.store.insert(self.noun, fields).expect("seed");
    }
}

/// A module that declares a table with a hook rule and never writes the hook: it keeps the
/// trait's `erase_sql`, which refuses.
#[allow(dead_code)]
pub struct Forgetful(pub Probe);

impl NativeModule for Forgetful {
    fn native_api(&self) -> u32 {
        self.0.native_api()
    }
    fn module(&self) -> Module {
        self.0.module()
    }
    fn register(&self, ctx: &Ctx) {
        self.0.register(ctx)
    }
    fn declares_sql(&self) -> bool {
        self.0.declares_sql()
    }
    fn migrations(&self) -> Vec<ModuleMigration> {
        self.0.migrations()
    }
    fn holds_personal_data(&self) -> bool {
        true
    }
    fn person_tables(&self) -> Vec<PersonTable> {
        vec![PersonTable::hook_rows(
            "note",
            &["title"],
            "a rule nobody wrote",
        )]
    }
}
