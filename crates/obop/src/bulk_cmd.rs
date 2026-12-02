//! `obop upsert MODEL FILE [--by id|F1,F2] [--mode partial] [--dry-run] [--key KEY]` and
//! `obop bulk-delete MODEL FILE [--by id|F1,F2] [--mode partial] [--dry-run] [--key KEY]` (D103):
//! the file goes through the same `bulk_upsert` and `bulk_delete` commands as REST and MCP, as the
//! caller of the token, so every permission, row rule, guard and limit applies. Without a token a
//! person with database access can use `--dev-auth` on a local database, as with `obop call`.
//!
//! The file of `upsert` is a CSV file (a header of field names; with `--by id` the column `id`)
//! or, when its name ends in `.json`, a JSON list of objects. The file of `bulk-delete` is a text
//! file with one record id on each line, or, when its name ends in `.json`, a JSON list of ids or
//! (with `--by F1,F2`) of objects that hold the key fields.

use super::{Exit, Opts, call_failure, fail, open_app, principal, refused_answer};
use obop_commands::{CallError, Surface, Value, Vault, errors};
use std::process::ExitCode;

pub struct Args<'a> {
    pub model: &'a str,
    pub file: &'a str,
    /// `id` or the field names of a unique rule, separated by commas.
    pub by: Option<&'a str>,
    pub mode: Option<&'a str>,
    pub dry_run: bool,
    pub key: Option<&'a str>,
}

fn int(v: Option<&Value>) -> i64 {
    match v {
        Some(Value::Int(n)) => *n,
        _ => 0,
    }
}

fn read(file: &str) -> Result<String, ExitCode> {
    let bytes = std::fs::read(file).map_err(|e| fail(&format!("cannot read {file}: {e}")))?;
    String::from_utf8(bytes).map_err(|_| fail(&format!("{file} is not UTF-8 text")))
}

fn json_list(file: &str, text: &str) -> Result<Vec<Value>, ExitCode> {
    let j: serde_json::Value =
        serde_json::from_str(text).map_err(|e| fail(&format!("{file} is not JSON: {e}")))?;
    match Value::from_json(&j) {
        Value::List(l) => Ok(l),
        _ => Err(fail(&format!("{file} must hold a JSON list"))),
    }
}

/// The `key` input: absent for `id`, else the list of field names.
fn key_input(by: Option<&str>) -> Option<Value> {
    match by {
        None | Some("id") => None,
        Some(list) => Some(Value::List(
            list.split(',').map(|f| Value::text(f.trim())).collect(),
        )),
    }
}

pub fn upsert(o: &Opts, a: &Args) -> Exit {
    let text = read(a.file)?;
    let mut input: Vec<(&str, Value)> = Vec::new();
    if a.file.ends_with(".json") {
        input.push(("rows", Value::List(json_list(a.file, &text)?)));
    } else {
        input.push(("csv", Value::Text(text)));
    }
    run(o, a, "bulk_upsert", input)
}

pub fn delete(o: &Opts, a: &Args) -> Exit {
    let text = read(a.file)?;
    let mut input: Vec<(&str, Value)> = Vec::new();
    if a.file.ends_with(".json") {
        let list = json_list(a.file, &text)?;
        let by_ids = list.iter().all(|v| matches!(v, Value::Text(_)));
        input.push((if by_ids { "ids" } else { "rows" }, Value::List(list)));
    } else {
        // One id on each line; a blank line is not a row.
        let ids: Vec<Value> = text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(Value::text)
            .collect();
        input.push(("ids", Value::List(ids)));
    }
    run(o, a, "bulk_delete", input)
}

fn run(o: &Opts, a: &Args, command: &str, mut input: Vec<(&str, Value)>) -> Exit {
    let app = open_app(o)?;
    let p = principal(&app, o)?;
    input.push(("mode", Value::text(a.mode.unwrap_or("all_or_nothing"))));
    input.push(("dry_run", Value::Bool(a.dry_run)));
    if let Some(k) = a.key {
        input.push(("idempotency_key", Value::text(k)));
    }
    if let Some(k) = key_input(a.by) {
        input.push(("key", k));
    }
    let input = Value::Map(input.into_iter().map(|(k, v)| (k.to_string(), v)).collect());
    let id = format!("{}.{command}", a.model);
    // The call is one request (see `call_json`).
    let (result, seen) = errors::requested(|| {
        app.dispatcher
            .call(Surface::Cli, &p, &mut Vault::new(), &id, &input)
    });
    let out = match result {
        Ok(r) => {
            if let Some(code) = refused_answer(&seen) {
                return Err(code);
            }
            r.value
        }
        Err(e) if seen.fault.is_some() => return Err(call_failure(&e, &seen)),
        Err(CallError::Handler(m)) => return Err(fail(&format!("error: {m}"))),
        Err(CallError::ApprovalRequired { plan_id }) => {
            println!("proposed, not run: a person with the right must approve plan {plan_id}");
            return Ok(());
        }
        Err(
            CallError::Forbidden(_) | CallError::UnknownCommand(_) | CallError::NotOnSurface(_),
        ) => {
            return Err(fail(&format!(
                "error: this token cannot {command} {} records (or there is no such model)",
                a.model
            )));
        }
        Err(e) => return Err(call_failure(&e, &seen)),
    };
    let Value::Map(m) = &out else {
        return Err(fail("error: unexpected answer"));
    };
    if let Some(Value::List(errs)) = m.get("errors") {
        for e in errs {
            let Value::Map(e) = e else { continue };
            let line = match e.get("line") {
                Some(Value::Int(l)) => format!(" (line {l})"),
                _ => String::new(),
            };
            let msg = match e.get("error") {
                Some(Value::Text(t)) => t.as_str(),
                _ => "",
            };
            let code = match e.get("code") {
                Some(Value::Text(c)) => format!("{c}: "),
                _ => String::new(),
            };
            eprintln!("row {}{line}: {code}{msg}", int(e.get("row")));
        }
        if m.get("errors_truncated") == Some(&Value::Bool(true)) {
            eprintln!("... and more; only the first 100 problems are listed");
        }
    }
    let (total, failed) = (int(m.get("total")), int(m.get("failed")));
    let dry = if a.dry_run {
        " (dry run: nothing was written)"
    } else {
        ""
    };
    let replayed = if m.get("replayed") == Some(&Value::Bool(true)) {
        " (this key was used before: nothing new was written)"
    } else {
        ""
    };
    if command == "bulk_upsert" {
        println!(
            "{total} row(s): created {}, updated {}, unchanged {}, failed {failed}{dry}{replayed}",
            int(m.get("created")),
            int(m.get("updated")),
            int(m.get("unchanged")),
        );
    } else {
        println!(
            "{total} row(s): deleted {}, missing {}, failed {failed}{dry}{replayed}",
            int(m.get("deleted")),
            int(m.get("missing")),
        );
    }
    if failed > 0 {
        return Err(fail(&format!("{failed} row(s) have problems")));
    }
    Ok(())
}
