//! SIE 4 export and import for the `accounting` models (docs/spec/accounting-se.md section 4).
//!
//! - `export`: a SIE file of the posted moves of one year, built from `accounting_account`,
//!   `accounting_move` and `accounting_move_line` (and the company name and organisation number
//!   of `accounting_se_company` when that package is installed).
//! - `import`: accounts, journals (one per voucher series), vouchers as draft moves with the
//!   series and number in `reference`, and optionally the real `accounting_move.post`.
//!
//! The same functions are behind the CLI (`obop sie export|import`) and the typed commands
//! `sie_exchange.export|import` (REST and MCP, [`command`]). The record layout of the file
//! itself is the `obop-sie` crate's, which has not been checked against the official SIE
//! specification.

pub(crate) mod command;
pub mod export;
pub mod import;

use obop_commands::{CallError, Dispatcher, Principal, Store, Surface, Value, Vault};
use serde_json::Value as J;
use std::collections::{HashMap, HashSet};

/// What the functions need of an instance: the dispatcher (every write goes through it, as the
/// caller) and the store (reads).
#[derive(Clone, Copy)]
pub struct Env<'a> {
    pub d: &'a Dispatcher,
    pub store: &'a Store,
}

/// The group that may export (read the books).
pub const EXPORT_GROUP: &str = "accounting.user";
/// The group that may import (create accounts and journals). Posting needs `accounting.approver`.
pub const IMPORT_GROUP: &str = "accounting.manager";
pub const APPROVER_GROUP: &str = "accounting.approver";

pub(crate) fn models_of(env: Env<'_>, p: &Principal) -> HashSet<String> {
    env.d
        .meta(Surface::Cli, p)
        .iter()
        .flat_map(|m| m.models.iter().map(|m| m.name.to_string()))
        .collect()
}

/// `(field value, record id)` of every record of a model.
pub(crate) fn existing(env: Env<'_>, model: &str, field: &str) -> HashMap<String, String> {
    env.store
        .backend()
        .list(model)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(id, f)| Some((f.get(field)?.as_str()?.to_string(), id)))
        .collect()
}

/// One command as the caller; the refusals in words.
pub(crate) fn call(env: Env<'_>, p: &Principal, cmd: &str, input: J) -> Result<J, String> {
    match env.d.call(
        Surface::Cli,
        p,
        &mut Vault::new(),
        cmd,
        &Value::from_json(&input),
    ) {
        Ok(r) => Ok(r.value.to_json()),
        Err(CallError::Handler(m)) => Err(format!("{cmd}: {m}")),
        Err(CallError::ApprovalRequired { plan_id }) => Err(format!(
            "{cmd} needs a person's approval (plan {plan_id}); run it as a signed-in person, not an agent"
        )),
        Err(CallError::Forbidden(_)) => Err(format!(
            "{cmd}: this token may not do that (the import runs as you; it needs the groups of the models it writes)"
        )),
        Err(e) => Err(format!("{cmd}: {e:?}")),
    }
}

/// A yes or no input such as `dry_run`, as the APIs and the command line send it: `true`, `1`
/// and `yes` in any case are yes; `false`, `0`, `no` and a value that is left out are no.
/// Anything else is refused: a call that asked for nothing to be written must not write because
/// its word was not understood (docs/ISSUES.md Q9).
pub(crate) fn yes_no(v: Option<&Value>, name: &str) -> Result<bool, String> {
    let refused =
        || format!("{name} must be true or false (also yes, no, 1 or 0); nothing was written");
    match v {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(Value::Int(n @ (0 | 1))) => Ok(*n == 1),
        Some(Value::Text(t)) => match t.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" => Ok(true),
            "false" | "0" | "no" => Ok(false),
            _ => Err(refused()),
        },
        _ => Err(refused()),
    }
}

const RATE_LIMIT_TEXT: &str = "too many bulk imports";

/// `bulk_create` with an optional source key (`table` and one id per row). With `wait` a rate
/// limit (OBOP_BULK_PER_MINUTE) is waited out; without it the refusal is the answer, and a re-run
/// resumes because every step is idempotent.
pub(crate) fn bulk(
    env: Env<'_>,
    p: &Principal,
    model: &str,
    rows: Vec<J>,
    source: Option<(&str, &str, Vec<String>)>,
    wait: bool,
) -> Result<(), String> {
    let mut input = serde_json::json!({"rows": rows, "mode": "all_or_nothing"});
    if let Some((system, table, ids)) = source {
        input["source"] = serde_json::json!({"system": system, "table": table, "ids": ids});
    }
    let cmd = format!("{model}.bulk_create");
    let mut tries = 0;
    let answer = loop {
        match call(env, p, &cmd, input.clone()) {
            Ok(a) => break a,
            Err(e) if wait && e.contains(RATE_LIMIT_TEXT) && tries < 30 => {
                tries += 1;
                eprintln!(
                    "bulk import rate limit reached; waiting 61 seconds (OBOP_BULK_PER_MINUTE)"
                );
                std::thread::sleep(std::time::Duration::from_secs(61));
            }
            Err(e) => return Err(e),
        }
    };
    let failed = answer["failed"].as_i64().unwrap_or(0);
    if failed > 0 || answer["ok"] == J::Bool(false) {
        let first: Vec<String> = answer["errors"]
            .as_array()
            .map(|l| {
                l.iter()
                    .take(3)
                    .map(|e| {
                        format!(
                            "row {}: {}",
                            e["row"].as_i64().unwrap_or(0),
                            e["error"].as_str().unwrap_or("")
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        return Err(format!(
            "{cmd}: {failed} row(s) refused, nothing of this batch was created; {}",
            first.join("; ")
        ));
    }
    Ok(())
}

/// `YYYY-MM-DD` from a SIE date.
pub fn iso(d: obop_sie::Date) -> String {
    format!("{:04}-{:02}-{:02}", d.year, d.month, d.day)
}

/// A SIE date from `YYYY-MM-DD`.
pub(crate) fn from_iso(s: &str) -> Option<obop_sie::Date> {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    obop_sie::Date::new(
        s[0..4].parse().ok()?,
        s[5..7].parse().ok()?,
        s[8..10].parse().ok()?,
    )
}

/// Today (UTC) as a SIE date, from the system clock.
pub fn today() -> obop_sie::Date {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let z = (secs / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u8;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u8;
    let year = (yoe + era * 400 + i64::from(month <= 2)) as u16;
    obop_sie::Date::new(year, month, day).unwrap_or(obop_sie::Date {
        year: 1970,
        month: 1,
        day: 1,
    })
}
