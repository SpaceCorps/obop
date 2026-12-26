//! `obop e_document validate FILE` as a process: it needs the file only, no database and no token.

use std::process::{Command, Output};

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_obop"))
        .args(args)
        // An address that cannot be opened: the command must not try.
        .env("OBOP_DATABASE_URL", "postgres://nobody@127.0.0.1:1/none")
        .env_remove("OBOP_TOKEN")
        .output()
        .unwrap()
}

fn own(file: &str) -> String {
    format!(
        "{}/../../testdata/e-invoices/own/{file}",
        env!("CARGO_MANIFEST_DIR")
    )
}

fn validate(file: &str) -> (Option<i32>, String) {
    let o = run(&["e_document", "validate", &own(file)]);
    (o.status.code(), String::from_utf8(o.stdout).unwrap())
}

#[test]
fn the_exit_code_says_whether_there_are_errors() {
    let (code, out) = validate("01-valid-cii-one-line.xml");
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("No errors found."), "{out}");
    assert!(out.contains("Rules checked: "), "{out}");

    let (code, out) = validate("06-error-no-due-date-no-terms.xml");
    assert_eq!(code, Some(0), "a warning is not an error: {out}");
    assert!(out.contains("warning  BR-CO-25"), "{out}");

    let (code, out) = validate("05-error-wrong-total.xml");
    assert_eq!(code, Some(1), "{out}");
    assert!(
        out.contains("error    BR-CO-15  total with VAT is 1200.00"),
        "{out}"
    );

    let (code, out) = validate("08-not-an-einvoice.xml");
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("cannot be read"), "{out}");
}

#[test]
fn a_missing_file_or_name_is_said_in_words() {
    let o = run(&["e_document", "validate", "/nowhere/invoice.xml"]);
    assert_eq!(o.status.code(), Some(1));
    let err = String::from_utf8(o.stderr).unwrap();
    assert!(err.contains("cannot read /nowhere/invoice.xml"), "{err}");
    let o = run(&["e_document", "validate"]);
    assert!(!o.status.success());
    let err = String::from_utf8(o.stderr).unwrap();
    assert!(err.contains("obop e_document validate FILE"), "{err}");
}
