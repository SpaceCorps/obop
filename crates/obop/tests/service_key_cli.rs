//! `obop service-key hash` through the real binary (D102): a key goes in on standard input and
//! only its hash comes out. (A terminal is refused; that branch is tested on the function, since a
//! test has no terminal.)

use std::io::Write;
use std::process::{Command, Stdio};

fn run(input: &str) -> std::process::Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_obop"))
        .args(["service-key", "hash"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn the_hash_of_a_piped_key_is_printed_and_the_key_is_not() {
    let key = format!("outside-{}", "k3y9x7q2m5w8z1".repeat(3));
    let out = run(&format!(
        "{key}
"
    ));
    assert!(out.status.success(), "{out:?}");
    let stdout = String::from_utf8(out.stdout).unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(stdout.starts_with("obop-key-hash-v1:"), "{stdout}");
    assert!(!stdout.contains(&key) && !stderr.contains(&key), "{stderr}");
}

#[test]
fn a_short_key_is_refused_with_a_failure_and_is_not_repeated() {
    let out = run("tooshort
");
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    assert!(!String::from_utf8(out.stderr).unwrap().contains("tooshort"));
}
