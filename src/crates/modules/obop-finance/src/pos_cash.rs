//! The till's rules on the server: the opening cash it proposes, one open session at a time, no
//! payment into a session that is closed, and the drawer a cash refund comes out of.
//!
//! The opening cash a till proposes (docs/ISSUES.md Q16) is the cash counted when the till last
//! closed; when that close was not counted, or the till never closed, its usual opening cash. The
//! server decides it, so the command line, REST, MCP and the register screen get the same answer:
//!
//! - `pos_opening.propose` (`config`: the till's id) says what a new session of the till opens
//!   with and where it comes from;
//! - `pos_session.create` without `opening_cash` opens with that amount (the till's
//!   `default_opening_cash` is then only the fallback that `fill_from` already gives).
//!
//! "Last" is the latest closing instant (`closed_at`, stamped by the close action since pos
//! 0.6.0); a session closed before that has only its closing day, and comes after every session
//! with an instant on an earlier day; two old sessions closed on one day are ordered by their id
//! (the order they were opened in).
//!
//! A till has one drawer, so only one of its sessions is open at a time, and a sale of a closed
//! session is not paid any more: its cash would be counted in no drawer.
//!
//! A cash refund of a sale whose session is already closed (U8, pos 0.7.0) is paid out of the
//! drawer of the session open at the sale's till at that moment: the refund records that session
//! in `refund_session_id` in the same unit as the move (chosen while the sale is still paid; pos
//! 0.7.2, U20), and
//! its expected cash subtracts the cash of such refunds. With no session open at the till such a refund is refused: its cash would leave no
//! session's drawer. A sale refunded while its own session is open needs nothing: it simply stops
//! counting as paid there.

use obop_commands::{Dispatcher, Principal, Store, Value, has_stored_answer};
use obop_registry::{CommandDef, FieldDef, FieldKind, ModelDef, Module};
use obop_storage::{Backend, Fields};
use obop_types::DataClass;
use serde_json::Value as J;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

const MODEL: &str = "pos_opening";
const GROUP: &str = "pos.user";

pub fn module() -> Module {
    let f = |name, description| FieldDef::new(name, description, DataClass::None, false, GROUP);
    Module {
        id: "pos_opening".into(),
        name: "Till opening cash".into(),
        description: "What a new session of a till opens with".into(),
        models: vec![ModelDef {
            name: MODEL,
            description: "`propose` says what a new session of a till (config: its id) opens with: the cash counted when the till last closed, or the till's usual opening cash when that close was not counted or the till never closed. pos_session.create without opening_cash uses the same amount",
            read_group: GROUP,
            write_group: GROUP,
            access: None,
            fields: vec![
                f("config", "Input: the id of the till (pos_config)"),
                // Financial as pos_session.closing_cash is: the answer is often that figure, so a
                // caller who is shown it masked there gets it masked here too.
                FieldDef::new(
                    "opening_cash",
                    "Answer: the proposed opening cash in minor units",
                    DataClass::Financial,
                    false,
                    GROUP,
                )
                .kind(FieldKind::Money),
                f(
                    "source",
                    "Answer: last_close (the cash counted when the till last closed), till_default (the till's usual opening cash) or none",
                ),
                f(
                    "session_id",
                    "Answer: the session whose closing cash it is, if any",
                ),
            ],
            commands: vec![CommandDef::new(
                "propose",
                "The opening cash a new session of the till (config) gets when none is given: the cash counted at its last close; when that close was not counted, or the till never closed, the till's default_opening_cash",
                GROUP,
            )],
            ext: Default::default(),
        }],
        ..Module::default()
    }
}

fn text(f: &Fields, k: &str) -> String {
    f.get(k).and_then(J::as_str).unwrap_or_default().to_string()
}

/// The proposal: (amount, source, session id).
pub fn propose(
    b: &dyn Backend,
    config: &str,
) -> Result<(Option<i64>, &'static str, String), String> {
    let sessions = b.list("pos_session").map_err(|e| e.to_string())?;
    // The latest close, counted or not: an older count is not what the drawer holds now (M168).
    let last = sessions
        .iter()
        .filter(|(_, f)| text(f, "config_id") == config && text(f, "state") == "closed")
        .max_by(|(ia, a), (ib, b)| {
            // The day first (an instant starts with its day), then the instant, then the id.
            let day = |f: &Fields| {
                let at = text(f, "closed_at");
                if at.len() >= 10 {
                    at[..10].to_string()
                } else {
                    text(f, "closed_on")
                }
            };
            (day(a), text(a, "closed_at"), ia).cmp(&(day(b), text(b, "closed_at"), ib))
        });
    if let Some((id, f)) = last
        && let Some(counted) = f.get("closing_cash").and_then(J::as_i64)
    {
        return Ok((Some(counted), "last_close", id.clone()));
    }
    let till = b.get("pos_config", config).map_err(|e| e.to_string())?;
    match till.and_then(|f| f.get("default_opening_cash").and_then(J::as_i64)) {
        Some(v) => Ok((Some(v), "till_default", String::new())),
        None => Ok((None, "none", String::new())),
    }
}

fn input_text(v: &Value, k: &str) -> String {
    match v {
        Value::Map(m) => match m.get(k) {
            Some(Value::Text(t)) => t.to_string(),
            _ => String::new(),
        },
        _ => String::new(),
    }
}

/// The open session of the till of a paid sale whose own session is closed, when the sale was
/// paid partly in cash: the session whose drawer pays the refund out. `Ok(None)` when nothing has
/// to be recorded (no cash, or the sale's session is still open).
pub fn refund_session(b: &dyn Backend, order: &str) -> Result<Option<String>, String> {
    let Some(o) = b.get("pos_order", order).map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    if text(&o, "state") != "paid" {
        return Ok(None);
    }
    let cash: i64 = b
        .find("pos_payment", "order_id", &J::from(order))
        .map_err(|e| e.to_string())?
        .iter()
        .filter(|(_, p)| text(p, "method") == "cash")
        .filter_map(|(_, p)| p.get("amount").and_then(J::as_i64))
        .sum();
    if cash == 0 {
        return Ok(None);
    }
    let own = text(&o, "session_id");
    let Some(session) = b.get("pos_session", &own).map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    if text(&session, "state") != "closed" {
        return Ok(None);
    }
    let till = text(&session, "config_id");
    let open: Vec<String> = open_sessions(b, &till)?
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    match open.as_slice() {
        [one] => Ok(Some(one.clone())),
        [] => Err("This sale was paid in cash in a session that is closed, and no session is open at its till to pay the refund out of. Open a session at the till, then refund the sale.".into()),
        _ => Err("Several sessions are open at this till, so the refund cannot tell which drawer pays it out. Close all but one, then refund the sale.".into()),
    }
}

/// The sessions of a till that are open.
fn open_sessions(b: &dyn Backend, till: &str) -> Result<Vec<(String, Fields)>, String> {
    Ok(b.find("pos_session", "config_id", &J::from(till))
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter(|(_, s)| text(s, "state") == "open")
        .collect())
}

/// Refuse to open a second session of a till: it has one drawer, and each session would expect the
/// cash in it (M167). The call that asks holds the write lock, so two registers cannot both pass.
fn refuse_second_session(b: &dyn Backend, till: &str) -> Result<(), String> {
    match open_sessions(b, till)?.first() {
        Some((_, s)) => Err(format!(
            "This till already has an open session, opened on {}. Close it before opening another one.",
            text(s, "opened_on")
        )),
        None => Ok(()),
    }
}

/// The tills the rows of a bulk create name (`rows` or `csv`); a file that cannot be read is left
/// to the command, which says what is wrong with it.
fn tills_of_rows(input: &Value) -> Vec<String> {
    let Value::Map(m) = input else {
        return Vec::new();
    };
    match (m.get("rows"), m.get("csv")) {
        (Some(Value::List(rows)), _) => rows.iter().map(|r| input_text(r, "config_id")).collect(),
        (_, Some(Value::Text(t))) => {
            let Ok(table) = obop_commands::csv::parse(t.as_bytes(), obop_commands::csv::MAX_ROWS)
            else {
                return Vec::new();
            };
            let Some(at) = table.headers.iter().position(|h| h == "config_id") else {
                return Vec::new();
            };
            table
                .rows
                .iter()
                .filter_map(|r| r.get(at).cloned())
                .collect()
        }
        _ => Vec::new(),
    }
}

/// The same rule for a bulk create, whose rows go past the wrapper of `create`. A repeated call
/// with an idempotency key that already has its answer gets it back.
fn refuse_second_sessions(b: &dyn Backend, p: &Principal, input: &Value) -> Result<(), String> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    if has_stored_answer(b, now, "pos_session", p, input) {
        return Ok(());
    }
    let mut named = HashSet::new();
    for till in tills_of_rows(input).into_iter().filter(|t| !t.is_empty()) {
        if !named.insert(till.clone()) {
            return Err(
                "A till has one open session at a time: name each till in one row only.".into(),
            );
        }
        refuse_second_session(b, &till)?;
    }
    Ok(())
}

/// A sale of a closed session is not paid any more (M166): the session has counted its drawer, so
/// the cash would be in no session's drawer.
fn refuse_closed_session(b: &dyn Backend, order: &str) -> Result<(), String> {
    let Some(o) = b.get("pos_order", order).map_err(|e| e.to_string())? else {
        return Ok(());
    };
    let session = b
        .get("pos_session", &text(&o, "session_id"))
        .map_err(|e| e.to_string())?;
    match session {
        Some(s) if text(&s, "state") == "closed" => Err("The session of this sale is closed, so the sale cannot be paid. Cancel it and ring it up again in an open session.".into()),
        _ => Ok(()),
    }
}

pub fn register(d: &Arc<Dispatcher>, store: &Store) {
    let m = module();
    let b = store.backend();
    d.register(
        &m,
        MODEL,
        "propose",
        Box::new(move |input| {
            let config = input_text(input, "config");
            if config.is_empty() {
                return Err("config is required: the id of the till".into());
            }
            if b.get("pos_config", &config)
                .map_err(|e| e.to_string())?
                .is_none()
            {
                return Err(format!("no till {config:?}"));
            }
            let (amount, source, session) = propose(&*b, &config)?;
            Ok(Value::map([
                ("config", Value::text(&config)),
                ("opening_cash", amount.map_or(Value::Null, Value::Int)),
                ("source", Value::text(source)),
                ("session_id", Value::text(&session)),
            ]))
        }),
    );
    let b = store.backend();
    d.around(
        "pos_order.refund",
        Box::new(move |_, input, inner| {
            let id = input_text(input, "id");
            // Which drawer pays out is decided while the sale is still paid, under the write lock
            // that also serialises the close of a session, and handed to the action, which writes
            // it in its own unit with the move (U20): a refused refund leaves no session on the
            // sale, and a refund and its drawer are stored together or not at all.
            let session = if id.is_empty() {
                None
            } else {
                refund_session(&*b, &id)?
            };
            match (session, input) {
                (Some(session), Value::Map(m)) => {
                    let mut with = m.clone();
                    with.insert(
                        obop_commands::ACTION_STAMP.into(),
                        Value::map([("refund_session_id", Value::text(&session))]),
                    );
                    inner(&Value::Map(with))
                }
                _ => inner(input),
            }
        }),
    );
    let b = store.backend();
    d.around(
        "pos_order.pay",
        Box::new(move |_, input, inner| {
            refuse_closed_session(&*b, &input_text(input, "id"))?;
            inner(input)
        }),
    );
    let b = store.backend();
    d.around(
        "pos_session.bulk_create",
        Box::new(move |p, input, inner| {
            refuse_second_sessions(&*b, p, input)?;
            inner(input)
        }),
    );
    let b = store.backend();
    d.around(
        "pos_session.create",
        Box::new(move |_, input, inner| {
            let config = input_text(input, "config_id");
            if config.is_empty() {
                return inner(input);
            }
            refuse_second_session(&*b, &config)?;
            let given = matches!(input, Value::Map(m) if m.contains_key("opening_cash"));
            if given {
                return inner(input);
            }
            match propose(&*b, &config)? {
                (Some(v), "last_close", _) => {
                    let mut with = input.clone();
                    if let Value::Map(m) = &mut with {
                        m.insert("opening_cash".into(), Value::Int(v));
                    }
                    inner(&with)
                }
                _ => inner(input),
            }
        }),
    );
}
