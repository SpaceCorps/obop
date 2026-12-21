# native-build: a customer build of obop in miniature

This directory is a Rust workspace of its own. It is what a customer of obop writes (D98): a
module crate, a binary that lists the module in a `Build`, and tests that use the test kit. CI
builds and tests it, so a change to the native API that breaks a customer crate fails here.

```
native/visits/     the module crate: a NativeModule with one model and one command
bin/               the binary `example-obop` (obop::run(build())), and the tests of the build
rust-toolchain.toml, Cargo.toml, Cargo.lock    what a customer carries from obop's src/ workspace
```

The guide for the author of a customer crate is [Customer builds](../../../docs/CUSTOMER-BUILDS.md). Run it from this
directory:

```
cargo test --locked
cargo run --locked -p example-obop -- --version
cargo run --locked -p example-obop -- modules check
```

Nothing here is a template to publish: the names, the author and the licence are made up.
