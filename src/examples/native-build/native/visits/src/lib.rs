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
//!
//! A read-only model and a job that acts as an account (D100 Decision 13): `visit_count` holds one
//! record per site with the number of visits, and is written only by a direct holder of
//! `visits.loader` (`read_only`, D103). Every evening at 18:00 in Stockholm the schedule
//! `visits.publish_counts` makes a job of the kind `publish_counts` in the queue `visits.counts`,
//! whose handler acts as the local account `visits-loader`: it reads the visits and writes the
//! counts with `bulk_upsert`, as that account would by hand. An administrator creates the account
//! and gives it `visits.loader` and `visits.reader`, and nothing else.

use obop_commands::Value;
use obop_native::{
    Ctx, HandlerCtx, JobAccount, JobHandler, NATIVE_API_VERSION, NativeModule, NewSchedule, Outcome,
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
/// The read-only model of the counts per site, and the group that writes it (D103).
pub const COUNTS: &str = "visit_count";
pub const LOADER: &str = "visits.loader";
/// The queue, the kind and the schedule of the job that publishes the counts, and the account it
/// acts as (D100 Decision 13).
pub const COUNTS_QUEUE: &str = "visits.counts";
pub const PUBLISH: &str = "publish_counts";
pub const NIGHTLY: &str = "visits.publish_counts";
pub const ACCOUNT: &str = "visits-loader";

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

    /// The counts per site: read-only, so only a direct holder of `visits.loader` writes them.
    fn counts() -> ModelDef {
        let field =
            |name, description| FieldDef::new(name, description, DataClass::None, false, READER);
        ModelDef {
            name: COUNTS,
            description: "The number of visits of a site, published by a job",
            read_group: READER,
            write_group: LOADER,
            access: None,
            fields: vec![
                // The key of `bulk_upsert`: one record per site.
                field("site", "The site").required().unique(),
                field("visits", "How many visits the site had").kind(FieldKind::Number),
            ],
            commands: vec![],
            ext: Default::default(),
        }
        .read_only()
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
            models: vec![Self::def(), Self::counts()],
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
        vec![
            JobHandler::new(QUEUE, BOOK, book_inspection),
            // D100 Decision 13: this one acts as the account `visits-loader`.
            JobHandler::acting_as(COUNTS_QUEUE, PUBLISH, ACCOUNT, publish_counts),
        ]
    }

    fn schedules(&self) -> Vec<NewSchedule> {
        vec![
            NewSchedule::new(DAILY, QUEUE, BOOK, "0 6 * * *").zone("Europe/Stockholm"),
            NewSchedule::new(NIGHTLY, COUNTS_QUEUE, PUBLISH, "0 18 * * *").zone("Europe/Stockholm"),
        ]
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

/// The handler of `publish_counts`, as the account `visits-loader`: it reads every visit through
/// the module's command and writes one count per site with `bulk_upsert` (keyed by the site), so
/// the read-only model is written exactly as that account would write it by hand, with its
/// permissions and in its name. A refusal of a call is the attempt's failure: a store that was
/// busy is tried again, anything else (the account lost its group, the input is wrong) is not.
fn publish_counts(_ctx: &Ctx, job: &HandlerCtx<'_>, account: &JobAccount) -> Outcome {
    if job.lease_lost() {
        return Outcome::retriable("the lease was lost");
    }
    let visits = match account.call(&format!("{MODEL}.list"), &Value::Map(BTreeMap::new())) {
        Ok(r) => r.value,
        Err(e) => return refused(&e),
    };
    // `list` answers the rows of its first page, which is all the fixture has; a publisher of more
    // rows pages with `search` and its cursor (D78).
    let Value::List(rows) = visits else {
        return Outcome::permanent("site_visit.list did not answer a list");
    };
    let mut per_site: BTreeMap<String, i64> = BTreeMap::new();
    for row in &rows {
        if let Value::Map(r) = row
            && let Some(Value::Text(site)) = r.get("site")
        {
            *per_site.entry(site.clone()).or_default() += 1;
        }
    }
    let rows: Vec<Value> = per_site
        .into_iter()
        .map(|(site, n)| Value::map([("site", Value::Text(site)), ("visits", Value::Int(n))]))
        .collect();
    let input = Value::map([
        ("rows", Value::List(rows)),
        ("key", Value::List(vec![Value::text("site")])),
    ]);
    match account.call(&format!("{COUNTS}.bulk_upsert"), &input) {
        Ok(_) => Outcome::Done,
        Err(e) => refused(&e),
    }
}

fn refused(e: &obop_commands::CallError) -> Outcome {
    let text = format!("{e:?}");
    if text.contains("storage_busy") {
        Outcome::retriable(&text)
    } else {
        Outcome::permanent(&text)
    }
}
