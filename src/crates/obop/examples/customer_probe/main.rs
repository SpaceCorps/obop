//! A customer's binary in miniature (D98, C2): the stock obop plus one native module. The test
//! `tests/native_build.rs` starts this program and checks what the command line, MCP and the
//! other surfaces say about the module. It is not part of the release build (`cargo build` does
//! not build examples) and not an example for a customer to copy; the fixture in `examples/native-build` is that (D98 C4).
//!
//! Environment variables let the test make the module different on purpose: `PROBE_LICENCE`
//! changes its licence, `PROBE_API` the native API it says it was written for, `PROBE_GROUP`
//! the one permission group its model reads and writes with (for example `platform.admin`),
//! `PROBE_SQL=1` makes the module declare SQL of its own (D99, S1) and `PROBE_OPTIONAL=1`
//! compiles it in as an optional module (D98 C3), on only where `OBOP_OPTIONAL_MODULES` names
//! `probe`. `PROBE_SECOND=1` adds a second, optional module `second` that depends on `probe`
//! (so that listing it without `probe` is refused). `PROBE_STEPS=ok` gives the probe two SQL
//! migration steps and the declaration (D99, S2); `PROBE_STEPS=grant` makes the second one a
//! grant, which the lint refuses; `PROBE_STEPS=undeclared` lists steps without declaring SQL.
//! `PROBE_ERASE` says how a person is erased from the probe's `note` table (D99 Decision 16).
//! `PROBE_INDEX=1` declares an index on the title of the probe's model (D78).
//! `PROBE_ID` gives the module another id: `ai` is the module a customer had before obop took the
//! name (Z42).
//! `PROBE_REACH` adds what the build serves and reaches (`reach.rs`): `on` declares the probe's
//! route tree and adds its provider, `broken` declares a tree that `obop serve` refuses.

mod probe;
mod reach;

fn main() -> std::process::ExitCode {
    let mut module = probe::Probe::new();
    if let Ok(licence) = std::env::var("PROBE_LICENCE") {
        module.meta = obop_registry::ModuleMeta::customer(
            "Example Customer AB",
            &licence,
            "A probe module of an example customer build",
        )
        .with_version("0.3.1");
    }
    if let Some(api) = std::env::var("PROBE_API").ok().and_then(|v| v.parse().ok()) {
        module.api = api;
    }
    if let Ok(group) = std::env::var("PROBE_GROUP") {
        let group: &'static str = Box::leak(group.into_boxed_str());
        module.reader = group;
        module.writer = group;
    }
    if let Ok(id) = std::env::var("PROBE_ID") {
        module.id = Box::leak(id.into_boxed_str());
    }
    if std::env::var("PROBE_SQL").is_ok_and(|v| v == "1") {
        module.sql = true;
    }
    if std::env::var("PROBE_INDEX").is_ok_and(|v| v == "1") {
        module.indexed = true;
    }
    match std::env::var("PROBE_STEPS").as_deref() {
        Ok("ok") => {
            module.sql = true;
            module.migrations = probe::probe_steps();
        }
        Ok("grant") => {
            module.sql = true;
            module.migrations = probe::probe_steps();
            module.migrations[1] = obop_native::ModuleMigration::sql(
                "let everyone read",
                "GRANT SELECT ON {schema}.note TO PUBLIC;",
            );
        }
        Ok("undeclared") => module.migrations = probe::probe_steps(),
        _ => {}
    }
    // `PROBE_ERASE` makes the module say how a person is erased from its `note` table (D99
    // Decision 16): `delete`, `hook`, `hook-fails` (the code deletes, then fails), `no-tables`
    // (holds personal data, declares no table) or `forgot` (a hook rule and no hook).
    let forgot = std::env::var("PROBE_ERASE").is_ok_and(|v| v == "forgot");
    match std::env::var("PROBE_ERASE").as_deref() {
        Ok("delete") => module.erase = probe::EraseMode::Delete,
        Ok("hook") => module.erase = probe::EraseMode::Hook,
        Ok("hook-fails") => module.erase = probe::EraseMode::HookFails,
        Ok("no-tables") => module.erase = probe::EraseMode::NoTables,
        _ => {}
    }
    let build = obop::Build::stock().identity("Example Customer", "build-1");
    let build = if forgot {
        build.module(probe::Forgetful(module))
    } else if std::env::var("PROBE_OPTIONAL").is_ok_and(|v| v == "1") {
        build.optional(module)
    } else {
        build.module(module)
    };

    let mut build = if std::env::var("PROBE_SECOND").is_ok_and(|v| v == "1") {
        build.optional(probe::Probe {
            id: "second",
            noun: "second_note",
            reader: "second.reader",
            writer: "second.writer",
            meta: obop_registry::ModuleMeta::customer(
                "Example Customer AB",
                "LicenseRef-Example-Customer",
                "A second probe module that needs the first",
            )
            .with_version("0.1.0")
            .with_dependency("probe", "^0.3"),
            ..probe::Probe::new()
        })
    } else {
        build
    };
    match std::env::var("PROBE_REACH").as_deref() {
        Ok("on") => build = build.route_tree(reach::tree()).provider(reach::provider()),
        Ok("broken") => build = build.route_tree(reach::broken_tree()),
        _ => {}
    }
    obop::run(build)
}
