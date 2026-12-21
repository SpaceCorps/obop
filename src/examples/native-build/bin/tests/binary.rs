//! The binary of the build, started as a process: it says who it is and which modules it holds,
//! and its own install gate passes. This is what an operator sees.

use std::process::Command;

fn run(args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_example-obop"))
        .args(args)
        .output()
        .expect("the binary starts");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn the_version_names_the_build_and_its_module() {
    let (code, out, err) = run(&["--version"]);
    assert_eq!(code, 0, "{err}");
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 4, "{lines:?}");
    assert!(lines[0].starts_with("obop "), "{}", lines[0]);
    assert_eq!(lines[1], "build: Example Customer 0.1.0");
    assert_eq!(
        lines[2],
        format!("native api: {}", obop_native::NATIVE_API_VERSION)
    );
    assert_eq!(
        lines[3],
        "module: visits 0.1.0 (customer; author Example Customer AB; licence LicenseRef-Example-Customer)"
    );
}

#[test]
fn modules_check_passes_over_the_stock_modules_and_the_customers() {
    let (code, out, err) = run(&["modules", "check"]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.lines().any(|l| l == "ok    visits"), "{out}");
    assert!(out.lines().any(|l| l == "ok    base"), "{out}");
}

#[test]
fn the_command_line_lists_the_commands_of_the_module() {
    let (code, out, err) = run(&["commands", "--db", "memory:", "--dev-auth"]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(
        out.lines().any(|l| l.starts_with("site_visit.tally")),
        "{out}"
    );
}
