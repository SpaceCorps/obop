use super::failed;

/// A restore into a database where the model that a step reads has no table fails at the step that
/// reads its view, and `--force` fails the same way: the message says what to do first (round 4;
/// no server is needed here).
#[test]
fn a_restore_that_fails_because_a_model_has_no_table_says_so_and_not_only_force() {
    let hint = format!(
        "module alpha sql step 0001 (x) failed: relation \"mod_alpha._own_alpha_item\" does not exist (SQLSTATE 42P01); the step reads {{schema}}._own_alpha_item, the view of a typed model of this module: it exists only when the model has its own table (`{}` makes it)",
        obop_migrate::modsteps::LAYOUT_APPLY_COMMAND
    );
    let e = failed("alpha", &hint, 12);
    assert!(e.starts_with("restore_modules_failed: the 12 records are restored"));
    assert!(e.contains("has no table in this database"), "{e}");
    assert!(e.contains("obop storage layout apply MODEL"), "{e}");
    // Any other failure keeps the old advice.
    let e = failed("alpha", "a statement failed", 3);
    assert!(
        e.contains("run the same command again with --force, which wipes the module's schema"),
        "{e}"
    );
    assert!(!e.contains("has no table"), "{e}");
}
