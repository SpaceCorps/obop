# How to write a customer crate

Audience: a Rust developer who builds obop together with native module crates of their own, as a customer build (D98, ratified by OR-41). Everything here is checked against the code: the library `crates/obop`, the crate `crates/kernel/obop-native`, the test kit `crates/obop/src/testkit.rs` and the fixture `examples/native-build`, which CI builds and tests. What is not checked is said where it comes up (section 9).

If you want to add an app without writing Rust, you want `docs/MODULES.md` instead: a package (X1) is a text file and needs no build of your own.

## 1. What a customer build is

A customer build is a Rust workspace of your own. It depends on obop's crates at one exact git commit, on your own module crates, and it calls `obop::run` with a `Build` that lists your modules. The result is your binary and your image, not the stock one.

- The stock image and the marketplace never load native code. There is no plugin ABI, no dynamic loading, and no registry that installs a crate. Native code reaches an instance only by being compiled into the binary by whoever builds it.
- obop's core stays generic. Your rules, schemas, providers and jobs live in your crates. If you need something that every customer of this kind needs, ask for it in obop.
- obop is Apache-2.0, and your own crates are yours, under your own terms. You keep obop's `LICENSE` and `NOTICE` with the build. This is the project's reading of its licence and is not legal advice.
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
- a module's metadata says first-party, the author is empty or SpaceCorps, or the licence is empty or exactly Apache-2.0 (a customer that publishes a module under Apache-2.0 writes an SPDX expression or a `LicenseRef`);
- an id is not well formed or is taken by another module, a model name is taken by another module or by obop (the tables obop keeps for itself are reserved), a version is not semantic, `requires_core` does not match, or a dependency is not registered before the module;
- a permission group `ns.name` belongs to the namespace of another module that does not use it (a module may use any group that exists, `platform.admin` included);
- `register` leaves a declared model out, or replaces or adds a model that `module()` does not name.

Your modules register after the built-in ones and before the installer of packages, in the order of the `Build`. A package can depend on your module, and cannot take its id or its model names.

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

The native API is the trait, `Ctx`, `JobHandler`, the job types it re-exports from `obop_jobs` (D100 Decision 12) and the number in `obop-native`, plus the types a module has to name: from `obop_registry`, `Module`, `ModuleMeta` (made by `ModuleMeta::customer`, never by a struct literal), `ModelDef`, `FieldDef`, `FieldKind` and `CommandDef`; from `obop_commands`, `Value`, `Dispatcher` (`register_crud` and `register`) and `Store`; and in the library, `Build`, `BuildError`, `run` and `App`. Everything else in obop's crates is internal and may change without a bump, even where Rust lets your crate name it.

Before 1.0 the native API is not one of obop's public contracts and has no deprecation window. A breaking change is allowed with a bump of the number and a line in the release notes. The fixture compiles a crate against these types, so a change that breaks the fixture is a change to the native API.

## 7. Moving your pin

1. Read the release notes since your pin for a native API version bump.
2. Copy obop's `Cargo.lock` and `rust-toolchain.toml` at the new commit over yours and check that the profile settings still match (`layout.rs` fails when they do not).
3. Change the `rev` of every obop dependency to the new full hash.
4. Build and run your tests, including the three kit checks. A compile error or a refused build says what moved.
5. If your module needs a change, change `native_api()` only after you have checked the module against the new API.

## 8. What the kit does not do

- It starts no server and no process. A route is checked by its binding, not by a request.
- It does not read a module's route trees, providers or SQL migration steps. Those are separate records and each brings its own checks. Its jobs it runs with `start_jobs`, on SQLite in memory only.
- It does not sandbox anything. A customer module is trusted code in the same process, with the same access as obop's own modules to every record and every sealed secret of its instance. A crate you pull in from a third party is your supply chain.
- A module that panics or blocks shares the process with the rest of obop.

## 9. What is verified

The fixture `examples/native-build` is built and tested in CI (`cargo test --locked` from its directory, plus `cargo fmt --check` and `cargo clippy -D warnings`). Its tests run the kit over the example module, start its binary as a process, and check the layout guards of section 2. The kit's own tests are in `crates/obop/tests/testkit.rs`: each of the three checks passes for a sound module and fails for a command left out of MCP, a command that `register` never binds, and a route bound to either.

Not verified: a git dependency on obop from another repository (the fixture uses paths with the same relative layout), the build-stamp behaviour of a dependency that has no checkout, a toolchain other than the one in `rust-toolchain.toml`, and any platform other than the CI's Linux and the Windows machine the package was developed on.
