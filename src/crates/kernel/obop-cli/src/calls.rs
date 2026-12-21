//! Typed calls and cursor streaming over the CLI surface.

use obop_commands::{Principal, Surface, Value, Vault, errors, names};
use std::process::ExitCode;

/// The line and the exit status of a command whose call failed. Both are decided with the
/// answers of the other surfaces (`obop_commands::errors::classify_with`): the documented
/// `error: Handler("...")` line and status 1 for the errors that have always existed, and for a
/// call whose request met a refusal of the store (D74) the code word, what became of the call's
/// own changes and status 75, "try again later". `seen` is what the request did to the store
/// (`errors::requested` ran the call).
pub fn call_failure_line(e: &obop_commands::CallError, seen: &errors::Outcome) -> (String, u8) {
    let c = errors::classify_with(e, seen);
    (format!("error: {}", c.cli), c.exit)
}

pub fn call_failure(e: &obop_commands::CallError, seen: &errors::Outcome) -> ExitCode {
    let (line, status) = call_failure_line(e, seen);
    eprintln!("{line}");
    ExitCode::from(status)
}

/// A call that returned an answer, but whose request met a refusal of the store that the answer
/// rests on (a read that came back empty): the same line and status as a failed call, never a
/// result that looks complete. `None` when the answer stands.
pub fn refused_answer(seen: &errors::Outcome) -> Option<ExitCode> {
    let c = errors::storage_outcome(seen, false)?;
    eprintln!("error: {}", c.cli);
    Some(ExitCode::from(c.exit))
}

/// The kind `obop call` types a `field=value` by: the field in the caller's metadata, else (a
/// model with typed commands only, such as `bank_matching`, has no `list` and so is not in the
/// metadata) the field as its module registered it (Q9). Anything unknown is text.
pub fn cli_kind(
    d: &obop_commands::Dispatcher,
    meta: &[obop_commands::ModuleInfo],
    model: &str,
    field: &str,
) -> &'static str {
    meta.iter()
        .flat_map(|m| &m.models)
        .find(|m| m.name == model)
        .and_then(|m| m.fields.iter().find(|f| f.name == field))
        .map(|f| f.kind)
        .or_else(|| {
            d.model_fields(model)?
                .into_iter()
                .find(|f| f.name == field)
                .map(|f| f.kind.name())
        })
        .unwrap_or("text")
}

/// A command-line value as the JSON type its field's kind takes: a number or money field an
/// integer, a bool field a boolean, a `json` field any JSON value (`'{"a":1}'`, `'"text"'`), a
/// `text_list` field a JSON array (`'["a","b"]'`). A value that does not parse stays a string, and
/// the command's own check refuses it where the kind takes no string (a `text_list`); a `json`
/// field takes a bare word as the JSON string it is, so a text is quoted only to be unambiguous.
fn cli_value(kind: &str, v: &str) -> Value {
    let typed = match kind {
        "number" | "money" => v.parse().map(Value::Int).ok(),
        "bool" => v.parse().map(Value::Bool).ok(),
        "json" => serde_json::from_str(v).ok().map(|j| Value::from_json(&j)),
        "text_list" => serde_json::from_str::<serde_json::Value>(v)
            .ok()
            .filter(serde_json::Value::is_array)
            .map(|j| Value::from_json(&j)),
        _ => None,
    };
    typed.unwrap_or_else(|| Value::text(v))
}

/// One call of `obop call` against an open dispatcher.
pub fn call_in(
    dispatcher: &obop_commands::Dispatcher,
    p: &Principal,
    model: &str,
    command: &str,
    kv: &[&str],
) -> Result<(serde_json::Value, Vec<String>), ExitCode> {
    let id = names::from_cli(&[model, command]).ok_or(ExitCode::from(2))?;
    // Command-line values are all text; give number, money and bool fields their JSON types so
    // typed fields (D47) validate the same way as over REST. Anything else stays a string.
    let meta = dispatcher.meta(Surface::Cli, p);
    let kind_of = |field: &str| cli_kind(dispatcher, &meta, model, field);
    let input = Value::Map(
        kv.iter()
            .filter_map(|p| p.split_once('='))
            .map(|(k, v)| {
                // `list` and `search` options (D49): limit=5 offset=10 filter='[{...}]' order='[...]'.
                if matches!(command, "list" | "search") {
                    match k {
                        "limit" | "offset" => {
                            if let Ok(n) = v.parse() {
                                return (k.to_string(), Value::Int(n));
                            }
                        }
                        "filter" | "order" | "aggregate" => {
                            if let Ok(j) = serde_json::from_str(v) {
                                return (k.to_string(), Value::from_json(&j));
                            }
                        }
                        _ => {}
                    }
                }
                (k.to_string(), cli_value(kind_of(k), v))
            })
            .collect(),
    );
    dispatch_call(dispatcher, p, &id, &input).map_err(|(line, status)| {
        eprintln!("{line}");
        ExitCode::from(status)
    })
}

/// The call of `obop call`: the answer and the names of the fields withheld from it, or the line
/// and the exit status to print. The call is one request, with the scope the HTTP server opens for
/// a handler, so that the guard holds and a failure can say what the call changed (D74).
pub fn dispatch_call(
    dispatcher: &obop_commands::Dispatcher,
    p: &Principal,
    id: &str,
    input: &Value,
) -> Result<(serde_json::Value, Vec<String>), (String, u8)> {
    let (result, seen) =
        errors::requested(|| dispatcher.call(Surface::Cli, p, &mut Vault::new(), id, input));
    match result {
        // A read that was refused and came back empty is not a complete answer either.
        Ok(r) => match errors::storage_outcome(&seen, false) {
            Some(c) => Err((format!("error: {}", c.cli), c.exit)),
            None => Ok((r.value.to_json(), r.denied.clone())),
        },
        // What the line says, and the exit status, are decided with the other surfaces' answers.
        Err(e) => Err(call_failure_line(&e, &seen)),
    }
}

/// What `read_all` read.
pub struct Read {
    /// How many rows were handed over.
    pub sent: usize,
    /// The fields withheld from the caller on any page, each once.
    pub denied: Vec<String>,
    /// The watermark of an `updated_since` read, from its last page.
    pub next_since: Option<String>,
}

/// Every row of `search` over `kv`, page by page by the cursor, each handed to `each` as it is
/// read, and what was read. A page is a full call: the row rules run on every page.
pub fn read_all(
    dispatcher: &obop_commands::Dispatcher,
    p: &Principal,
    model: &str,
    kv: &[&str],
    each: &mut dyn FnMut(&serde_json::Value),
) -> Result<Read, ExitCode> {
    let mut base: Vec<String> = kv
        .iter()
        .filter(|a| {
            !["after=", "offset=", "total=", "aggregate="]
                .iter()
                .any(|k| a.starts_with(k))
        })
        .map(|a| a.to_string())
        .collect();
    let has = |base: &[String], k: &str| base.iter().any(|a| a.starts_with(k));
    if !has(&base, "limit=") {
        base.push("limit=1000".into());
    }
    if !has(&base, "order=") && !has(&base, "updated_since=") {
        base.push("order=[{\"field\":\"id\"}]".into());
    }
    base.push("total=none".into());
    let mut after: Option<String> = None;
    let mut sent = 0usize;
    let mut denied: Vec<String> = Vec::new();
    loop {
        let mut args = base.clone();
        if let Some(a) = &after {
            args.push(format!("after={a}"));
        }
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let (value, page_denied) = call_in(dispatcher, p, model, "search", &refs)?;
        for d in page_denied {
            if !denied.contains(&d) {
                denied.push(d);
            }
        }
        for row in value["rows"].as_array().into_iter().flatten() {
            each(row);
            sent += 1;
        }
        match value["next"].as_str() {
            Some(n) => after = Some(n.to_string()),
            None => {
                return Ok(Read {
                    sent,
                    denied,
                    next_since: value["next_since"].as_str().map(String::from),
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// `obop call` gives a `json` field any JSON value and a `text_list` field an array, so the
    /// kinds of D104 can be written from the command line as they are over REST.
    #[test]
    fn cli_values_of_the_kinds_of_d104_are_json() {
        assert_eq!(
            cli_value("json", r#"{"a":[1,true,null]}"#),
            Value::from_json(&json!({"a": [1, true, null]}))
        );
        assert_eq!(cli_value("json", "5"), Value::Int(5));
        assert_eq!(cli_value("json", r#""x""#), Value::text("x"));
        assert_eq!(cli_value("json", "{broken"), Value::text("{broken"));
        assert_eq!(
            cli_value("text_list", r#"["a","b"]"#),
            Value::List(vec![Value::text("a"), Value::text("b")])
        );
        // Not an array: stays a string, which the command refuses for a `text_list`.
        assert_eq!(cli_value("text_list", "a,b"), Value::text("a,b"));
        assert_eq!(
            cli_value("text_list", r#"{"a":1}"#),
            Value::text(r#"{"a":1}"#)
        );
        // The kinds that were typed before are unchanged, and a numeric stays its text.
        assert_eq!(cli_value("number", "7"), Value::Int(7));
        assert_eq!(cli_value("bool", "true"), Value::Bool(true));
        assert_eq!(cli_value("numeric", "1.50"), Value::text("1.50"));
        assert_eq!(cli_value("text", "7"), Value::text("7"));
    }
}
