//! The build of the example customer: stock obop plus the module of `example-visits`. The binary
//! calls `obop::run(build())`, and the tests make apps from the same `build()`, so what they
//! check is what the binary runs.

use obop::Build;

/// The customer's build. The name and revision are what `--version` prints for the build; a real
/// customer passes its own name and the commit of its own repository.
pub fn build() -> Build {
    Build::stock()
        .identity("Example Customer", env!("CARGO_PKG_VERSION"))
        .module(example_visits::Visits)
}
