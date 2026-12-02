//! A customer's binary in miniature (D98, C2): the stock obop plus one native module. The test
//! `tests/native_build.rs` starts this program and checks what the command line, MCP and the
//! other surfaces say about the module. It is not part of the release build (`cargo build` does
//! not build examples) and not an example for a customer to copy; C4 adds the fixture for that.
//!
//! Three environment variables let the test make the module different on purpose: `PROBE_LICENCE`
//! changes its licence, `PROBE_API` the native API it says it was written for and `PROBE_GROUP`
//! the one permission group its model reads and writes with (for example `platform.admin`).
//! `PROBE_SQL=1` makes the module declare SQL of its own (D99, S1). `PROBE_STEPS=ok` gives it two
//! SQL migration steps and the declaration (D99, S2); `PROBE_STEPS=grant` makes the second one a
//! grant, which the lint refuses; `PROBE_STEPS=undeclared` lists steps without declaring SQL.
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
    if std::env::var("PROBE_SQL").is_ok_and(|v| v == "1") {
        module.sql = true;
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
    let mut build = obop::Build::stock()
        .identity("Example Customer", "build-1")
        .module(module);
    match std::env::var("PROBE_REACH").as_deref() {
        Ok("on") => build = build.route_tree(reach::tree()).provider(reach::provider()),
        Ok("broken") => build = build.route_tree(reach::broken_tree()),
        _ => {}
    }
    obop::run(build)
}
