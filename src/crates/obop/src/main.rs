//! The `obop` binary: one call into the library (D98). Everything, the command line, the start-up
//! and the linked modules, is in `lib.rs`, so that another crate can build the same server. The
//! stock binary compiles in no customer module.

fn main() -> std::process::ExitCode {
    obop::run(obop::Build::stock())
}
