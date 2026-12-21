//! `obop routes status [ROUTE] [--caller WHO] [--json]` (D102 R5, Decision 17): for every route of
//! the build's module route trees, who answers it, its calls of the last 28 days by owner, and
//! whether an open route has no limit per address. It is the command line's word for the command
//! `route_owner.status`, which REST and MCP have under that name, so a person, a script and an
//! agent all read the same answer under the same permission (the group `routes.operator`).

use super::{Exit, Opts, call_json, fail};

/// One line of text for a route. The columns are as wide as the widest value, so that the output
/// reads in a terminal and splits on spaces in a script.
fn table(rows: &[serde_json::Value], caller: Option<&str>) -> Vec<String> {
    let text = |r: &serde_json::Value, k: &str| r[k].as_str().unwrap_or("").to_string();
    let num = |r: &serde_json::Value, k: &str| r[k].as_i64().unwrap_or(0).to_string();
    let mut head = vec![
        "ROUTE", "OWNER", "CALLS", "LOCAL", "UPSTREAM", "ACCESS", "NOTE",
    ];
    if caller.is_some() {
        head.insert(2, "CALLER");
    }
    let mut lines: Vec<Vec<String>> = vec![head.iter().map(|s| s.to_string()).collect()];
    for r in rows {
        // An open route with no call in 28 days says both, so an idle route is seen as idle
        // whatever its access is.
        let mut notes: Vec<String> = Vec::new();
        if r["no_limit"] == true {
            notes.push("open route with no limit per address".to_string());
        } else if let Some(n) = r["limit_per_day"].as_i64() {
            notes.push(format!("open route, {n} calls per address and day"));
        }
        if r["idle"] == true {
            notes.push("no call in 28 days".to_string());
        }
        let note = notes.join("; ");
        let mut line = vec![
            text(r, "id"),
            text(r, "owner"),
            num(r, "calls"),
            num(r, "calls_local"),
            num(r, "calls_upstream"),
            text(r, "access"),
            note,
        ];
        if caller.is_some() {
            line.insert(2, num(r, "caller_calls"));
        }
        lines.push(line);
    }
    let cols = lines[0].len();
    let widths: Vec<usize> = (0..cols)
        .map(|c| {
            lines
                .iter()
                .map(|l| l[c].chars().count())
                .max()
                .unwrap_or(0)
        })
        .collect();
    lines
        .iter()
        .map(|l| {
            l.iter()
                .enumerate()
                .map(|(i, v)| {
                    if i + 1 == cols {
                        v.clone()
                    } else {
                        format!("{v:<w$}", w = widths[i])
                    }
                })
                .collect::<Vec<_>>()
                .join("  ")
                .trim_end()
                .to_string()
        })
        .collect()
}

pub fn status(o: &Opts, id: Option<&str>, caller: Option<&str>, json: bool) -> Exit {
    let mut kv: Vec<String> = Vec::new();
    if let Some(id) = id {
        kv.push(format!("id={id}"));
    }
    if let Some(c) = caller {
        kv.push(format!("caller={c}"));
    }
    let kv: Vec<&str> = kv.iter().map(String::as_str).collect();
    let (value, _) = call_json(o, "route_owner", "status", &kv)?;
    let rows = value["value"]
        .as_array()
        .or_else(|| value.as_array())
        .cloned()
        .unwrap_or_default();
    if json {
        println!("{}", serde_json::to_string_pretty(&rows).unwrap());
        return Ok(());
    }
    if rows.is_empty() {
        println!("no module route tree is declared by this build");
        return Ok(());
    }
    for line in table(&rows, caller) {
        println!("{line}");
    }
    Ok(())
}

/// `obop routes openapi CONTRACT [--out FILE]` (D102 R5): the OpenAPI document of one contract of
/// the build's route trees, with every route, written without a server and without a database, as
/// `obop openapi` writes the instance's. What a server gives a caller is the part of it whose group
/// the caller holds (`GET /api/openapi-<contract>.json`). Keys are sorted and the base address is
/// the placeholder of `obop openapi`, so the bytes are the same on every run.
pub fn openapi(o: &Opts, contract: &str, out: Option<&str>) -> Exit {
    let app = crate::memory_app(&o.build)?;
    let trees = app.route_trees();
    let Some(doc) =
        obop_http::routes::contract_document_of(&trees, contract, crate::openapi_cmd::BASE_URL)
    else {
        let known: std::collections::BTreeSet<&str> = trees
            .iter()
            .flat_map(|t| t.routes.iter().map(|r| r.contract.as_str()))
            .collect();
        return Err(fail(&format!(
            "error: no route of this build has the contract {contract}; the contracts are: {}",
            if known.is_empty() {
                "none (the build declares no route tree)".to_string()
            } else {
                known.into_iter().collect::<Vec<_>>().join(", ")
            }
        )));
    };
    let mut text = serde_json::to_string_pretty(&crate::openapi_cmd::sorted(doc))
        .expect("a JSON value serialises");
    text.push('\n');
    match out {
        Some(path) => std::fs::write(path, text.as_bytes())
            .map_err(|e| fail(&format!("cannot write {path}: {e}"))),
        None => {
            print!("{text}");
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_table_names_an_open_route_with_no_limit_and_a_route_with_no_call() {
        let rows = vec![
            json!({"id": "a.list", "owner": "local", "calls": 7, "calls_local": 5,
                   "calls_upstream": 2, "access": "key", "idle": false, "no_limit": false,
                   "limit_per_day": null}),
            json!({"id": "a.file", "owner": "local", "calls": 1, "calls_local": 1,
                   "calls_upstream": 0, "access": "open", "idle": false, "no_limit": true,
                   "limit_per_day": null}),
            json!({"id": "a.cap", "owner": "local", "calls": 1, "calls_local": 1,
                   "calls_upstream": 0, "access": "open", "idle": false, "no_limit": false,
                   "limit_per_day": 50}),
            json!({"id": "a.old", "owner": "upstream", "calls": 0, "calls_local": 0,
                   "calls_upstream": 0, "access": "key", "idle": true, "no_limit": false,
                   "limit_per_day": null}),
            json!({"id": "a.idle_open", "owner": "local", "calls": 0, "calls_local": 0,
                   "calls_upstream": 0, "access": "open", "idle": true, "no_limit": true,
                   "limit_per_day": null}),
            json!({"id": "a.idle_cap", "owner": "local", "calls": 0, "calls_local": 0,
                   "calls_upstream": 0, "access": "open", "idle": true, "no_limit": false,
                   "limit_per_day": 20}),
        ];
        let t = table(&rows, None).join("\n");
        assert!(t.starts_with("ROUTE"), "{t}");
        assert!(
            t.contains("a.file") && t.contains("open route with no limit per address"),
            "{t}"
        );
        assert!(
            t.contains("open route, 50 calls per address and day"),
            "{t}"
        );
        assert!(
            t.contains("a.old") && t.contains("no call in 28 days"),
            "{t}"
        );
        // An idle open route is named idle as well as open, with or without a limit.
        let o = t.lines().find(|l| l.starts_with("a.idle_open")).unwrap();
        assert!(
            o.ends_with("open route with no limit per address; no call in 28 days"),
            "{o}"
        );
        let c = t.lines().find(|l| l.starts_with("a.idle_cap")).unwrap();
        assert!(
            c.ends_with("open route, 20 calls per address and day; no call in 28 days"),
            "{c}"
        );
        // A route with calls and a key says nothing in the note column.
        let a = t.lines().find(|l| l.starts_with("a.list")).unwrap();
        assert!(a.ends_with("key"), "{a}");
    }
}
