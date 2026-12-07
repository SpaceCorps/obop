//! A small native module of an example customer build of obop (D98): site visits.
//!
//! It is written the way a customer writes one. It names the native API (`obop-native`) and the
//! registry and command types a module has to name, and nothing of the `obop` library: the module
//! declares what it is and binds its commands, and the binary decides that it is compiled in.
//!
//! One model, `site_visit`, with the commands every model gets (`get`, `list`, `search`,
//! `create`, `bulk_create`, `update`, `delete`) and one of its own, `tally`, which answers how
//! many visits there are. The surfaces (the command line, REST, MCP, OpenAPI and the metadata of
//! the back office) are generated from this declaration, so the module has all of them or none.
//!
//! One job handler and one schedule (D100 Decision 12): every morning at 06:00 in Stockholm the
//! schedule `visits.daily` puts a job of the kind `book_inspection` in the module's queue
//! `visits`, and the handler books an inspection visit with the module's own context.

use obop_commands::Value;
use obop_native::{
    Ctx, HandlerCtx, JobHandler, NATIVE_API_VERSION, NativeModule, NewSchedule, Outcome,
};
use obop_registry::{CommandDef, FieldDef, FieldKind, ModelDef, Module, ModuleMeta};
use obop_types::DataClass;
use std::collections::BTreeMap;

/// The id of the module: the namespace of its groups, and the name that
/// `OBOP_OPTIONAL_MODULES` and `obop modules list` use.
pub const ID: &str = "visits";
/// Who may read visits and who may change them. A group of the module's own namespace.
pub const READER: &str = "visits.reader";
pub const WRITER: &str = "visits.writer";
/// The model of the module.
pub const MODEL: &str = "site_visit";
/// The module's queue: its id, the namespace of its jobs.
pub const QUEUE: &str = "visits";
/// The kind of the job that books an inspection.
pub const BOOK: &str = "book_inspection";
/// The schedule that books one every morning. Its id starts with the module's id and a dot.
pub const DAILY: &str = "visits.daily";
/// The site of a visit the job books.
pub const INSPECTION_SITE: &str = "Scheduled inspection";

/// The module. It carries no state: a module is declared and registered, and the data is in the
/// store.
pub struct Visits;

impl Visits {
    fn def() -> ModelDef {
        let field =
            |name, description| FieldDef::new(name, description, DataClass::None, false, READER);
        ModelDef {
            name: MODEL,
            description: "A visit to a site",
            read_group: READER,
            write_group: WRITER,
            access: None,
            fields: vec![
                field("site", "The site that was visited").required(),
                field("visited_on", "The day of the visit").kind(FieldKind::Date),
                field("note", "What was seen").kind(FieldKind::LongText),
                // A command answers only with fields that its model declares: this is the answer
                // of `tally`.
                field("tally", "Answer of tally: the number of visits").kind(FieldKind::Number),
            ],
            commands: vec![{
                let mut c = CommandDef::new("tally", "Count the visits", READER);
                // It is about the model as a whole and takes no record id.
                c.whole_model = true;
                c
            }],
            ext: Default::default(),
        }
    }
}

impl NativeModule for Visits {
    fn native_api(&self) -> u32 {
        // The number this module was checked against. A build refuses a module that states
        // another one, so moving the pin of obop to a commit that changed the API stops at a
        // line that says so.
        NATIVE_API_VERSION
    }

    fn module(&self) -> Module {
        Module {
            id: ID.into(),
            name: "Visits".into(),
            description: "Visits to sites, with a count".into(),
            models: vec![Self::def()],
            // `customer` is the only way to say who wrote a module outside obop: the author and
            // the licence are the customer's, and the origin is "customer".
            meta: ModuleMeta::customer(
                "Example Customer AB",
                "LicenseRef-Example-Customer",
                "Visits to sites, with a count",
            )
            .with_version("0.1.0"),
            ..Module::default()
        }
    }

    fn register(&self, ctx: &Ctx) {
        let module = self.module();
        // The generated commands and their handlers.
        ctx.dispatcher.register_crud(&module, &ctx.store);
        // The module's own command.
        let store = ctx.store.clone();
        ctx.dispatcher.register(
            &module,
            MODEL,
            "tally",
            Box::new(move |_input| {
                let n = i64::try_from(store.count(MODEL)).unwrap_or(i64::MAX);
                Ok(Value::map([("tally", Value::Int(n))]))
            }),
        );
    }

    fn job_handlers(&self) -> Vec<JobHandler> {
        vec![JobHandler::new(QUEUE, BOOK, book_inspection)]
    }

    fn schedules(&self) -> Vec<NewSchedule> {
        vec![NewSchedule::new(DAILY, QUEUE, BOOK, "0 6 * * *").zone("Europe/Stockholm")]
    }

    fn seed_demo(&self, ctx: &Ctx) {
        let fields: BTreeMap<String, Value> = [
            ("site".to_string(), Value::text("Main street 1")),
            ("visited_on".to_string(), Value::text("2026-01-15")),
            ("note".to_string(), Value::text("Nothing to report")),
        ]
        .into();
        ctx.store.insert(MODEL, fields).expect("the demo visit");
    }
}

/// The handler of `book_inspection`: one visit, written with the module's own context. A job runs
/// at least once, so the note names the job: a second run of the same job is seen as such.
fn book_inspection(ctx: &Ctx, job: &HandlerCtx<'_>) -> Outcome {
    if job.lease_lost() {
        return Outcome::retriable("the lease was lost");
    }
    let fields: BTreeMap<String, Value> = [
        ("site".to_string(), Value::text(INSPECTION_SITE)),
        (
            "note".to_string(),
            Value::text(&format!("Booked by job {}", job.job().id)),
        ),
    ]
    .into();
    match ctx.store.insert(MODEL, fields) {
        Ok(_) => Outcome::Done,
        Err(e) => Outcome::retriable(&e),
    }
}
