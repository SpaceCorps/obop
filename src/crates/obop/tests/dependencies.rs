//! D27. Check Cargo's resolved paths so renaming a dependency cannot hide an edge.
use serde_json::Value;
use std::path::Path;
use std::process::Command;

#[test]
fn only_the_host_composes_business_implementations() {
    let output = Command::new(env!("CARGO"))
        .args([
            "metadata",
            "--locked",
            "--offline",
            "--format-version=1",
            "--no-deps",
        ])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let graph: Value = serde_json::from_slice(&output.stdout).unwrap();
    let crates = Path::new(graph["workspace_root"].as_str().unwrap()).join("crates");
    let mut violations = Vec::new();
    for package in graph["packages"].as_array().unwrap() {
        let owner = package["name"].as_str().unwrap();
        for dep in package["dependencies"].as_array().unwrap() {
            if dep["kind"] == "dev" {
                continue;
            }
            let Some(path) = dep["path"].as_str() else {
                continue;
            };
            let name = dep["name"].as_str().unwrap();
            let implementation =
                Path::new(path).starts_with(crates.join("modules")) && !name.ends_with("-api");
            if name == "obop" || name.ends_with("-testkit") || (implementation && owner != "obop") {
                violations.push(format!("{owner} -> {name}"));
            }
        }
    }
    assert!(
        violations.is_empty(),
        "invalid production dependencies: {violations:?}"
    );
}
