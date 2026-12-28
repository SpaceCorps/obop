# How to write a customer crate

Audience: a Rust developer who builds obop together with native module crates of their own, as a customer build (D98, ratified by OR-41). Everything here is checked against the code: the library `crates/obop`, the crate `crates/kernel/obop-native`, the test kit `crates/obop/src/testkit.rs` and the fixture `examples/native-build`, which CI builds and tests. What is not checked is said where it comes up (section 9).

If you want to add an app without writing Rust, you want `docs/MODULES.md` instead: a package (X1) is a text file and needs no build of your own.

## 1. What a customer build is

A customer build is a Rust workspace of your own. It depends on obop's crates at one exact git commit, on your own module crates, and it calls `obop::run` with a `Build` that lists your modules. The result is your binary and your image, not the stock one.

- The stock image and the marketplace never load native code. There is no plugin ABI, no dynamic loading, and no registry that installs a crate. Native code reaches an instance only by being compiled into the binary by whoever builds it.
- obop's core stays generic. Your rules, schemas, providers and jobs live in your crates. If you need something that every customer of this kind needs, ask for it in obop.
- obop uses AGPL-3.0-only. Review the terms of a linked build before distribution or network use. Keep `LICENSE`, `LICENSE-APACHE` and `NOTICE` with it and provide corresponding source as required. A successful build or metadata check does not establish licence compatibility.
- Your crates are outside obop's security support. obop's security fixes cover obop's crates. You take a fix by moving your pin and rebuilding, and the native API version tells you whether your crates still compile.

## 2. The layout

`examples/native-build` is the layout, in a form that builds in this repository:

```
Cargo.toml                 [workspace]; obop's crates in [workspace.dependencies]; the two profile settings
rust-toolchain.toml        a copy of obop's file
Cargo.lock                 committed; the packages obop also has are at obop's versions
native/visits/             your module crate: library, no binary
  src/lib.rs               impl obop_native::NativeModule
  tests/module.rs          the module's own tests, over every store
bin/                       your binary: src/lib.rs has build(), src/main.rs is obop::run(build())
  tests/parity.rs          surface parity, route parity, the install gate
  tests/binary.rs          the binary as a process: --version and modules check
  tests/layout.rs          the guards of this section
```

Your workspace names obop's crates by git at one full commit hash. The fixture uses paths into this checkout instead, which has the same relative layout:

```toml
obop = { git = "https://github.com/SpaceCorps/obop", rev = "<the 40 digit hash>" }
```

No branch, no tag, no `[patch]` of an obop crate. A path dependency is only for your own crates.

Cargo reads neither the lock file nor the profile sections of a dependency. So your workspace must carry what obop's root carries, or your release binary differs from the stock one:

- **Lock parity.** Every registry package that both lock files hold is at the same version with the same checksum. The simplest way is to start from obop's `Cargo.lock` at your pin and let Cargo add your own packages.
- **The toolchain.** The `rust-toolchain.toml` of obop at your pin.
- **The profiles.** `overflow-checks = true` for the release profile (without it, integer overflow wraps in a release build), and the optimised dependencies of the dev profile (`[profile.dev.package."*"] opt-level = 2`).

These guards belong to your repository, because only you can see both sides of the comparison. `examples/native-build/bin/tests/layout.rs` is a form you can copy. obop supplies the numbers they compare: the commit and the native API version, which `--version` prints.

## 3. A module

A module is a type that implements `obop_native::NativeModule`:

```rust
impl NativeModule for Visits {
    fn native_api(&self) -> u32 { NATIVE_API_VERSION }
    fn module(&self) -> Module { /* id, models, commands, metadata */ }
    fn register(&self, ctx: &Ctx) { /* bind the handlers */ }
    fn seed_demo(&self, ctx: &Ctx) { /* optional demo records */ }
}
```

- `native_api` is the version you checked the module against. Write `NATIVE_API_VERSION`. A build refuses a module that states another number, so a pin bump that changed the API stops at a line that says so, and not in the middle of a request.
- `module()` declares the module the way a built-in one does: an id, models, fields (each with a data class and a permission group) and commands. It is called more than once and must return the same thing each time. The id is the namespace of your groups: lowercase letters, digits and underscores, starting with a letter, at most 40 characters. The metadata comes from `ModuleMeta::customer(author, licence, summary)`, which sets the origin to customer. It never claims the author SpaceCorps or a first-party origin, and the build refuses a module that does.
- `register(&Ctx)` binds the handlers. `ctx.dispatcher.register_crud(&module, &ctx.store)` binds the generated commands (`get`, `list`, `search`, `create`, `bulk_create`, `update`, `delete`). `ctx.dispatcher.register(&module, model, command, handler)` binds a command of your own. Every model that `module()` declares must be registered, and a command that is declared and never bound is on no surface (the test kit finds it, section 5).
- A handler that is registered on `ctx.dispatcher` must not keep an `Arc` of the dispatcher: the dispatcher holds the handler, so that is a cycle and the instance is never released. Keep a `Weak`.
- `seed_demo` runs with the demo data of the built-in modules and under the same rule: only into an instance that holds no parties yet.

The module crate depends on `obop-native`, `obop-registry`, `obop-commands` and `obop-types`, and not on the `obop` library. The binary and the tests depend on `obop`.

### What the build checks

`App::with_build` refuses a build, with a line that names the module, when:

- the identity is not plain text (a name of 1 to 64 characters, a revision of at most 64);
- a module's `native_api()` is not `NATIVE_API_VERSION`;
- a module's metadata says first-party, the author is empty or SpaceCorps, or the licence is empty. A customer can independently select the same licence as the platform.
- an id is not well formed or is taken by another module, a model name is taken by another module or by obop (the tables obop keeps for itself are reserved), a version is not semantic, `requires_core` does not match, or a dependency is not registered before the module;
- a permission group `ns.name` belongs to the namespace of another module that does not use it (a module may use any group that exists, `platform.admin` included);
- `register` leaves a declared model out, or replaces or adds a model that `module()` does not name.

Your modules register after the built-in ones and before the installer of packages, in the order of the `Build`. A package can depend on your module, and cannot take its id or its model names.

### Reading the typed tables of your own models in SQL (D99 Decision 18)

A module that owns SQL (`declares_sql`, D99) can read the table of one of its own models in its own statements and steps, so that a view, a function or a report is set-based SQL over its records and not a copy. Three things are needed, all in code.

1. The model is on the typed layout, declared with the names of this crate: `ModelDef::with_typed(TypedSpec::new("order_line", IdType::Text, IdDefault::None, vec![TypedField::new("name", PgType::Text)], vec![])?)` (`TypedSpec`, `TypedField`, `PgType`, `IdType`, `IdDefault`, `EnumDef`, `DefaultForm`, `Identity` and `Gen` are re-exported by `obop-native`). A model on the document layout has no table with columns and is refused.
2. `sql_reads` says which columns: `vec![SqlRead::new("order_line", &["id", "name"]).with_personal(&["email"])]`. A column is `id` or a stored field. A field of the class `secret`, a field with no class and a field that is hidden on every screen are refused. The registry has no sealed kind of field, so that is all the check can see: a field that holds an envelope or another opaque value and is classed `internal` or `none` and shown on a screen is accepted and SQL reads the stored value, so class such a field `secret`. A field of personal or sensitive data, and a field with a permission group of its own (a group other than the model's read group), is refused unless it is named in `with_personal`, and `with_personal` takes only such fields: SQL applies no field group, so the name there is you saying that your statements see it for every row. `id` is plain and may stand in either list; the registry has no class for a model's key, so the build does not ask whether your key is a personal identifier (an e-mail address, a number of a person): if it is, name `id` in `with_personal` (it is accepted there), or better, let obop make the key (`IdDefault`). There is no wildcard: a column that is not named is never readable, and a column that a later release adds is not readable until you name it. The build is refused, with your module's and the model's name, when any of this is wrong.
3. The table and the grants exist: `obop storage layout apply order_line` (or the install of an empty model) makes the table, and `obop migrate run` (or `obop modules sql provision`) makes the grants and the view. `obop storage layout apply` makes them itself for a module that reads the model.

What you get. The group role of your module may `SELECT` the declared columns of the table and nothing else on it. You name it as `_own_order_line` in a statement (your schema is the search path) and `{schema}._own_order_line` in a migration step and in a function body: a view in your schema with the declared columns, that obop makes and keeps (the prefix `_own_` is reserved). A step may make your own views, functions and backfills over it, and the lint refuses a step that writes it, drops it or names the table itself. The lint reads the name `_own_order_line` however it is written (`{schema}._own_order_line`, `_own_order_line`, `"_own_order_line"`, in any case, in any other schema, in a string with escapes that it decodes as the server does): after `FROM`, `JOIN` or `USING` it is a read, anywhere else it is refused with the rule `import-write`, a row lock on it (`FOR UPDATE`, `FOR SHARE`) is refused with the rule `row-lock`, and the prefix `_own_` is reserved, so a string that holds the name as a word is refused too. Write a function body as `AS $$ ... $$`: a body written as `E'...'`, `U&'...'` or with a backslash is refused (`escape-body`). A view of your own over `_own_order_line` is yours, and a write to that view is not read by the lint. The database refuses it: the owner role that runs your steps holds no write right on `_own_order_line` (`42501`, when that role is not a superuser), and three rules on the view make an `INSERT`, `UPDATE` or `DELETE` to it, or to a view over it, fail with `the read view of a typed model is read only`, whoever runs it, a superuser too. The lint reads words and not values, so a name that a function builds from pieces (`'_o' || 'wn_x'`) passes the lint and the database refuses the write. A template of `EXECUTE format` may hold `%I` and `%L` (and the numbered `%1$I`, `%1$L`) only in these positions, after one of the words `from`, `into`, `update`, `join`, `table`, `only`, `index`, `view`, `sequence`, `column`, `constraint`, `exists`, `set` (not after the `SET` of an `ALTER`), `where`, `and`, `or`, `not`, `by`, `select`, `distinct`, `in`, `is`, `like`, `then`, `else`, `when`, `case`, `values`, `returning`, `using`, `type`, `trigger`, `on` (not after the `ON` of a `COMMENT`), `references`, `limit`, `offset`, `partition`, `of`, `as`, `default`, `to`, `between`, `ilike`, `with`, `escape`; a `%L` alone also after `date`, `time`, `timestamp`, `interval`, `zone`, `for`; or after one of the symbols `, ( . = < > + - * / | : [ ~ ! @ # ^ & % ?`. A `%I` right after `FROM`, `JOIN`, `INTO`, `UPDATE`, `ONLY`, `ON` or `REFERENCES` (and, outside a `CREATE`, after `TABLE`, `VIEW`, `SEQUENCE`, `INDEX` or `IF EXISTS`) is written `{schema}.%I`, because an unqualified name is looked up in `pg_catalog` first (`DELETE FROM {schema}.%I WHERE id = %L`): The lint is stricter than it was for every module that owns SQL, not only for one that declares reads (D99 Decision 18 (n) item 4): a template that `main` accepted may be refused now, and a step that has run and holds one stops the start of the build.  the words of the statement are written in the template, a placeholder for a word, for the name of a function or for a schema is refused (`quote_ident` leaves most words of the language bare, so `format('%I %I', 'drop', 'rule')` would be `drop rule`; write `{schema}.%I`, never `%I.%I`). A template that has a placeholder starts with `SELECT`, `INSERT`, `UPDATE`, `DELETE`, `WITH`, `CREATE`, `ALTER`, `DROP`, `TRUNCATE`, `COMMENT`, `REFRESH`, `ANALYZE` or `REINDEX`, must close every comment, string and quoted name it opens (an argument would close it), and may not make a function or a procedure (write the function in the step, where its body is read); a step that has run and holds a template that is refused now stops the start of the build. A function of yours may not be named `format` or `set_config`, has one `language` word, and `SET SCHEMA` is refused in a body. `RESET` (also `RESET search_path` and `RESET ALL`) and `DISCARD` are refused in a body, a template and a function header: a name followed by a dot that the statement does not define as an alias, a table, a common table expression or a variable is a schema, and only `{schema}` is yours. A model with row-level access rules (D58) needs no acknowledgement for a plain column: SQL applies no row rule, and declaring the read is your statement that your SQL sees every row. `EXECUTE function` is refused in a body: a variable can have that name (it is allowed only as the last clause of a `CREATE TRIGGER`). What a role that owns the table can still do on purpose: write the typed table by its own name with a statement that names it in a way the lint does not read (an alias, a common table expression or a table that has the name of the store's own schema, when that schema is not `public`; `public`, `pg_*`, `mod_*` and `obop*` are read as schemas wherever they stand), make a view of your own schema over it with that alias that shows a column you did not declare, or drop the rules by hand (a step cannot). The owner role is trusted code. A step that names a column you did not declare passes the lint and fails when it runs (`42703`). `obop migrate run` makes the view before it runs your steps, so a step can read it in the same run.

What you do not get. Row rules, field groups and masking are applied by commands and not by SQL: your statements see every row of the declared columns for every user. A deleted record is gone from the table; a record that is archived or cancelled is a row with a value, and your statement filters it. You cannot write the table: write through a command of your module. What you read can leave your module: a view over `_own_order_line` that your module exports (D99 Decision 17) shows its columns to the module that imports it, personal ones too, and the importing module needs no declaration of its own and is not asked to acknowledge it. Both sides are your code and both declare the export and the import, and the lint does not read columns, so no rule stops it: export a view that leaves out a personal column unless the importer is meant to have it. `obop storage layout revert` of a model that you read is refused until you take the read out. A rename or a drop of a field in a package update stops the start and says which column.

### Jobs and schedules

A module runs background work through the job runner of D100 (Decision 12, PROPOSED). It names its handlers and its schedules with two trait methods that have defaults (none), and reaches its own job state through `ctx.jobs`:

```rust
use obop_native::{Ctx, HandlerCtx, JobHandler, NativeModule, NewSchedule, Outcome};

impl NativeModule for Visits {
    // ... native_api, module, register as above ...

    fn job_handlers(&self) -> Vec<JobHandler> {
        vec![JobHandler::new("visits", "book_inspection", book_inspection)]
    }

    fn schedules(&self) -> Vec<NewSchedule> {
        vec![NewSchedule::new("visits.daily", "visits", "book_inspection", "0 6 * * *")
            .zone("Europe/Stockholm")]
    }
}

fn book_inspection(ctx: &Ctx, job: &HandlerCtx<'_>) -> Outcome {
    // ctx is the module's own context: its store, its SQL, its jobs, the connectors.
    // job is the claim: job.job(), job.payload(), job.lease_lost(), job.stopping(), job.extend().
    Outcome::Done
}
```

The rules:

- **The namespace.** A module's queues are its id, or its id and a dot and more (`visits`, `visits.reminders`). A schedule id starts with the id and a dot (`visits.daily`). The build refuses a handler or a schedule outside the namespace, a pair (queue, kind) or a schedule id named twice, a timetable or zone that is wrong or never fires, and more than 64 handlers or 64 schedules. `obop modules check` shows the refusal.
- **Where they run.** A process with the `workers` role runs the handlers of the build; a process with the `scheduler` role declares the schedules when it starts (`obop serve --roles`, D100 Decision 9). A module that is switched off (an optional module the instance does not name) has neither handlers nor schedules, and a schedule it declared earlier is paused at the next scheduler start (paused by `obop: not declared by this build`) and resumed when the module is on again. A schedule a person paused stays paused. The jobs already in its queue wait, untouched: the runner claims only queues it has a handler for.
- **What a handler gets.** The module's own `Ctx` (the same one `register` got) and its job as a `HandlerCtx`, which has no way to the job store. It answers an `Outcome`: `Done`, `More` with the next cursor, `Blocked` until a time, or a failure (`Outcome::retriable`, `Outcome::permanent`, and `.retry_after(..)` for a provider's `Retry-After`). A panic is a failed attempt of the handler's panic class (`JobHandler::on_panic`, retriable by default), and the worker goes on.
- **No connection across a provider call.** A handler must not hold a database connection while it waits on a provider. `ctx.sql` and `ctx.store` take a connection per call and give it back, and the runner holds none of the job store while a handler runs, so do the provider call between calls, never inside a callback that keeps a connection or a transaction open.
- **At least once.** A job may run twice (a lease that ran out, a crash). Make the effect idempotent: a key the receiver deduplicates, or a write that is the same when done again.
- **Your own writes are not fenced.** The job store refuses a stale holder's `complete` and `extend`, but a write through `ctx.sql` carries no guard (D100 Decision 12, Q210). A worker that stalled past its lease could write after another worker took the job. Check `job.lease_lost()` right before each write, and keep a resume cursor in `Outcome::More` (fenced), not in a module table.
- **The module's own state.** `ctx.jobs` (a `ModuleJobs`, `Some` for every module that is on) enqueues into the module's own queues only, and only with an idempotency key (`NewJob::new(queue, kind, payload).key(..)`), and reads only its own: `job(id)`, `history(id)`, `jobs(queue, state, limit)`, `queues()`, `schedules()` (with `next_slot_ms`), `fires(schedule, limit)` and `last_done(queue, kind)`; `Job::last_error_class()` says whether the last failure may pass on a retry. A job or a schedule of another module is answered as not found, and its queue is refused. The calls answer that the job store is not started until a process has attached one (`obop migrate jobs`, then a jobs role).
- **Make the job types with their constructors.** `NewJob::new` and `NewSchedule::new` and their builder methods, never a struct literal, so that a field can be added without a bump.

#### A job that acts as an account (D100 Decision 13, PROPOSED)

A job that must write as somebody, for example into a read-only model of another package (D103: only an account that holds the model's write group by name writes it), acts as an ordinary local account of the instance. The handler names the account, and every job of its queue and kind runs as it:

```rust
use obop_native::{Ctx, HandlerCtx, JobAccount, JobHandler, Outcome};

fn job_handlers(&self) -> Vec<JobHandler> {
    vec![JobHandler::acting_as("visits.counts", "publish_counts", "visits-loader", publish_counts)]
}

fn publish_counts(_ctx: &Ctx, job: &HandlerCtx<'_>, account: &JobAccount) -> Outcome {
    let rows = obop_commands::Value::List(vec![/* one row per site */]);
    let input = obop_commands::Value::map([
        ("rows", rows),
        ("key", obop_commands::Value::List(vec![obop_commands::Value::text("site")])),
    ]);
    match account.call("visit_count.bulk_upsert", &input) {
        Ok(_) => Outcome::Done,
        Err(e) => Outcome::permanent(&format!("{e:?}")),
    }
}
```

The rules:

- **The account exists already.** An administrator creates it (the command `user_account.add`, as for any account) and gives it only the groups the job needs, for a publisher the package's write group and its read group. obop makes no account for a job, gives it no group and has no new way to sign in. Name it in the code exactly as it signs in (lowercase letters, digits and `. _ - @`); the build refuses another spelling, and refuses an account that a handler of another module of the build names.
- **Checked at each attempt and each call.** Before the handler runs the account must exist, be enabled and hold no administrative group (`platform.*`, `*.admin`, `*_admin`); otherwise the attempt fails as permanent with the reason (a store that does not answer is retriable), and the handler is not called. Each `account.call` reads the account again: one that is disabled or given an administrative group during the attempt is refused from that call on, and the attempt then ends as permanent whatever the handler answers.
- **The account's own calls, narrowed.** A call has exactly the account's groups, the rule of a read-only model, the row rules and field groups, on the REST surface; a command that needs approval runs as it does for the account (approval is asked of an agent, not of an account). It is not a person: the commands only a person runs (approving or rejecting a plan) do not exist for it.
- **Only the module's own jobs.** A job of the handler made by a schedule the module declares or by `ctx.jobs.enqueue` runs as the account. For a job of a schedule the runner also checks that the job is what the module's declaration makes (the same queue and kind, and the declared payload until an attempt of the job has ended in `Outcome::More`, after which the payload is your own resume cursor) and that the stored schedule of that id is still a declared one: a person with `jobs.admin` who deletes the declared schedule and makes one of the same id with `schedule.create` gets a job that is refused. Do not start an idempotency key of your own with `schedule:`. The calls of a handler whose lease ran out are not stopped by obop: check `job.lease_lost()` before a write and write idempotently.
- **Logged.** Each attempt writes `job_ran_as` to the security log (the account, the job id, the attempt, the number of calls and refusals), and a refused one `job_account_refused` with the reason; the writes of a call name the account as their author, the surface `job` and the request `job:<job id>`.
- **In a test.** `testkit::add_account(&app, name, groups)` makes the account, and `testkit::start_jobs` runs the job as it; the fixture `examples/native-build` (`native/visits`, the test `the_evening_schedule_publishes_the_counts_as_the_loader_account`) does both.

In a test, `testkit::start_jobs(&app)` gives a job store in memory on a clock the test moves, with the build's schedules declared and a runner with its handlers: `rig.reach_next_slot("visits.daily")`, then `rig.wait_for_done("visits", "book_inspection", slot, timeout)`, and `rig.module("visits")` is the module's jobs handle (`examples/native-build/native/visits/tests/module.rs`).

### Optional modules

`Build::optional(module)` compiles a module in and leaves it off. It exists only where the operator lists its id in `OBOP_OPTIONAL_MODULES`, read when the process starts and nowhere else. A module that is off has no model, command, group, migration step or route and is on no surface, and its data stays where it is. A name in the list that is no optional module of the build ends the start. `Build::with_optional_modules("a,b")` gives the list in code, for tests.

## 4. The binary

```rust
fn main() -> std::process::ExitCode {
    obop::run(example_obop::build())
}
```

`build()` is a function in a library of your own, so that the binary and the tests make the same build:

```rust
pub fn build() -> obop::Build {
    obop::Build::stock()
        .identity("Your Name", "your-commit")
        .module(example_visits::Visits)
}
```

`--version` prints the stock first line, then the build's identity, the native API version, and one line for each module of your own. Every command of the command line sees your build (`serve`, `mcp`, `call`, `commands`, `modules check`, `modules list`, `modules labels`, `openapi`, and the operator commands that open an app).

The recommended image is built from the stock image of the same obop commit, which carries `LICENSE` and `NOTICE` byte for byte.

## 5. The test kit

The test kit is `obop::testkit`, behind the feature `testkit`. No release build and no image turns it on. Turn it on in the dev-dependencies of your tests:

```toml
[dev-dependencies]
obop = { git = "...", rev = "...", features = ["testkit"] }
```

Starting an app:

| Function | What it does |
|---|---|
| `App::in_memory(&build)` | An app of the build over a fresh in-memory store. Nothing is global, so two tests in one process share nothing |
| `App::in_postgres(&build, url)` | The same over a PostgreSQL database. The database is shared, so give your records values of your own |
| `testkit::in_each_store(&build, \|store, app\| ...)` | Runs a test over memory, SQLite in memory and, when `OBOP_TEST_POSTGRES_URL` is set, PostgreSQL |
| `testkit::call(app, "model.command", input)` | Calls a command on the REST surface as a principal that holds every group |

Checks, each with a twin that returns the findings:

| Function | What it checks |
|---|---|
| `assert_surface_parity(&app)` | Every command that a customer module declares is on the command line, in REST, in MCP and in the OpenAPI document, and the four agree on who may call it: a caller that holds one permission group sees the same commands of the module everywhere |
| `assert_surface_parity_of(&app, &["base"])` | The same for named modules, whoever wrote them |
| `assert_route_parity(&app, &routes)` | Every route binds a command that is on all four surfaces |
| `check_all_modules(&app).assert_passes()` | The install gate (D41) over every module of the build, as `obop modules check` runs it. A proprietary licence is a warning in `gate.warnings` and does not fail |
| `assert_sources_clean(dir)` | Your source does not spell the name of a table that obop keeps for itself |

What a finding looks like:

```
module visits: site_visit.tally is on the command line, REST, OpenAPI but not on MCP: a command is on every surface or on none
module visits: site_visit.tally is declared but is on no surface: bind it in `register` (a command with no handler is not registered)
route POST /visits/tally binds site_visit.tally, which is on the command line, REST, OpenAPI but not on MCP
```

How the kit reads each surface: the command line prints `catalog(Cli)`, `GET /api/commands` is `catalog(Rest)`, MCP is the real `tools/list` of the server over every page, and the OpenAPI document is made the way `obop openapi` makes it. The kit does not start a server and does not run the binary. Run the binary yourself in a test when you want that (`bin/tests/binary.rs`).

Route parity takes the routes from you: a list of `RouteBinding::new("GET /visits", "site_visit.list")`. A build can declare route trees (`Build::route_tree`, D102), but the kit does not read them from the app in this version, so it takes the list from you. Keep the list next to the routes it describes.

`assert_sources_clean` is a textual scan: it reads string literals (plain, raw and byte strings), skips comments and character literals, and does not see a name built at run time, or a string that goes on over more than one line. It fails when the directory is missing, has no `.rs` file or has a file it cannot read, so a wrong path never passes. It leaves out `device`, the one reserved name that is an everyday word (a field or a label of that name is common); every other table and reserved model name of obop is found. A customer module reaches its data through its models. A literal like `"auth_user"` handed to the store reaches the accounts without a command, a group or the audit trail.

A minimal test file for a customer build:

```rust
use obop::{app::App, testkit::*};

#[test]
fn the_build_is_sound() {
    let app = App::in_memory(&my_build::build()).unwrap();
    assert_surface_parity(&app);
    check_all_modules(&app).assert_passes();
}
```

## 6. The native API version

`NATIVE_API_VERSION` is an integer in `obop-types`, 1 since C2. It is bumped by any breaking change of the library's public API: a public item removed, renamed or changed in signature, a changed meaning of a trait method, a changed order or timing of the registration calls, a changed rule that the test kit asserts. Additions do not bump it. `--version` prints it.

The native API is the trait, `Ctx`, `JobHandler`, the job types it re-exports from `obop_jobs` (D100 Decision 12), `JobAccount` and `AccountUse` (D100 Decision 13, with `Response` and `CallError` of `obop_commands`, which `JobAccount::call` answers) and the number in `obop-native`, plus the types a module has to name: from `obop_registry`, `Module`, `ModuleMeta` (made by `ModuleMeta::customer`, never by a struct literal), `ModelDef`, `FieldDef`, `FieldKind` and `CommandDef`; from `obop_commands`, `Value`, `Dispatcher` (`register_crud` and `register`) and `Store`; and in the library, `Build`, `BuildError`, `run` and `App`. Everything else in obop's crates is internal and may change without a bump, even where Rust lets your crate name it.

Before 1.0 the native API is not one of obop's public contracts and has no deprecation window. A breaking change is allowed with a bump of the number and a line in the release notes. The fixture compiles a crate against these types, so a change that breaks the fixture is a change to the native API.

## 7. Moving your pin

1. Read the release notes since your pin for a native API version bump.
2. Copy obop's `Cargo.lock` and `rust-toolchain.toml` at the new commit over yours and check that the profile settings still match (`layout.rs` fails when they do not).
3. Change the `rev` of every obop dependency to the new full hash.
4. Build and run your tests, including the three kit checks. A compile error or a refused build says what moved.
5. If your module needs a change, change `native_api()` only after you have checked the module against the new API.

### When obop takes a name of yours

A new version of obop can bring a built-in module with an id or a model name that one of your modules has: 0.2.4 took the ids `ai` and `files` and the model names `ai`, `ai_session`, `ai_message`, `file_place` and `sso_grant`. Your build is then refused, whether the module is on or optional and off, with a line that names the module and this section. `obop serve`, `obop migrate`, `obop modules check` and `obop modules sql provision` all say it before they change anything. The prefix of a route tree is refused in the same way when a model has it (`/api/ai/` is the assistant's now).

`obop migrate` and `obop modules sql provision` did not look at the names before: they would make the schema of such a module and run its steps, although no start would accept the build.

A module cannot change its name in place, because its records are kept under its model names. Move while you are still on the pin you came from, which has room for both names:

1. Add the module to the build a second time under a new id, with new model names, permission groups and route prefix. Both are on.
2. Copy the records through commands, as docs/DEPLOY.md, "When a new version takes a name of yours", says for a package. Records get new ids.
3. A module that owns SQL has a new, empty schema `mod_<new id>` after `obop modules sql provision` and `obop migrate run`. Copy its tables as the owner role, in SQL. Its old schema stays until you drop it, and docs/DEPLOY.md, "Module SQL", "Taking a module out", has the statements for that.
4. Give people the new permission groups and tell the callers of your routes the new prefix.
5. Take the old module out of the build, then move the pin.

To avoid the next clash, begin the id of a module with your own name (`example_visits`, not `visits`).

## 8. What the kit does not do

- It starts no server and no process. A route is checked by its binding, not by a request.
- It does not read a module's route trees, providers or SQL migration steps. Those are separate records and each brings its own checks. Its jobs it runs with `start_jobs`, on SQLite in memory only.
- It does not sandbox anything. A customer module is trusted code in the same process, with the same access as obop's own modules to every record and every sealed secret of its instance. A crate you pull in from a third party is your supply chain.
- A module that panics or blocks shares the process with the rest of obop.

## 9. What is verified

The fixture `examples/native-build` is built and tested in CI (`cargo test --locked` from its directory, plus `cargo fmt --check` and `cargo clippy -D warnings`). Its tests run the kit over the example module, start its binary as a process, and check the layout guards of section 2. The kit's own tests are in `crates/obop/tests/testkit.rs`: each of the three checks passes for a sound module and fails for a command left out of MCP, a command that `register` never binds, and a route bound to either.

Not verified: a git dependency on obop from another repository (the fixture uses paths with the same relative layout), the build-stamp behaviour of a dependency that has no checkout, a toolchain other than the one in `rust-toolchain.toml`, and any platform other than the CI's Linux and the Windows machine the package was developed on.
