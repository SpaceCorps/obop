//! The typed command `invoice_credit.create`: credit a POSTED customer invoice with a DRAFT credit
//! invoice and a DRAFT reversing accounting move (docs/spec/accounting-se.md section 6.2).
//!
//! Ported in idea from open-accounting-sweden (`credit_invoice`: one credit per invoice, a credit
//! note cannot be credited, only an issued invoice qualifies), not in code.
//!
//! Representation: `invoice_line.quantity` is a whole number and `invoice.total_minor` is the sum
//! of the line amounts, so the credit invoice keeps each line's product, description and quantity
//! and carries a negated `unit_price_minor` (amount = quantity times unit price). It names the
//! invoice it credits (`credit_of`) and keeps its order and references. The reversing move swaps
//! debit and credit of every line of the original `invoice_posting` move (account, label, tax
//! kept) and stays a draft: posting it is `accounting_move.post`. A credit is dated today, or on
//! the date of the original entry when that is later. A row of `invoice_credit` (original, credit
//! invoice, move) is the link; its id is the original's, so an invoice gets one credit. Everything
//! is written in one batch, so a refusal writes nothing; references the original has already
//! (tax, accounts, journal, products) are not asked whether they may still be picked.
//!
//! The credit and its documents stay tied: the lines, customer, currency and order of a draft
//! credit note cannot be changed; cancelling it cancels its draft entry, frees the invoice for a
//! new credit and bills the freed time to the invoice again; its entry is posted only after the
//! note and after the entry it takes back; and the entry it takes back is neither reversed nor
//! cancelled while the credit stands. A link made by the import of another system (its id is the
//! credit invoice's) records what that system booked: its entry is posted without these rules, it
//! keeps from being reversed or cancelled only an entry whose items its own entry takes back, and a
//! draft that the import carried from that system (never in its books) can be cancelled.
//!
//! When the original was built by `time_billing`, its link rows are deleted so the entries can be
//! billed again. An agent may only dry-run. UNVERIFIED against Swedish rules.

use crate::invoice_posting::{booker, closed_period, entry_stands, link_of};
use crate::sie::{Env, call};
use obop_commands::{Actor, Dispatcher, Principal, Store, Value, Verdict};
use obop_registry::{CommandDef, FieldDef, FieldKind, ModelDef, Module};
use obop_storage::{Backend, Fields, Op};
use obop_types::DataClass;
use serde_json::{Value as J, json};
use std::collections::BTreeMap;
use std::sync::{Arc, Weak};

const MODEL: &str = "invoice_credit";
const GROUP: &str = "invoicing.user";
const LEDGER: &str = "accounting.user";

pub fn module() -> Module {
    let f = |name, description| FieldDef::new(name, description, DataClass::None, false, GROUP);
    Module {
        id: "se_invoice_credit".into(),
        name: "Credit invoice".into(),
        description: "Credits a posted customer invoice with a draft credit invoice and a draft reversing move".into(),
        models: vec![ModelDef {
            name: MODEL,
            description: "`create` credits a posted `invoice` that has an `invoice_posting` move: a DRAFT credit `invoice` (the same customer, currency, order and references, the same lines with negated unit prices, `credit_of` naming the original) and a DRAFT `accounting_move` that reverses the original move, both dated today. Rows of this model are the link (original invoice, credit invoice, move). Needs the invoicing module and the accounting package. UNVERIFIED against Swedish rules",
            read_group: GROUP,
            write_group: GROUP,
            access: None,
            fields: vec![
                f("invoice", "Input: the id or the number of the posted invoice to credit"),
                f("date", "Input, optional: the accounting date of the reversing move and the issue date of the credit invoice, YYYY-MM-DD; default is today, or the date of the original entry when that is later"),
                f("dry_run", "Input: only show what would be written").kind(FieldKind::Bool),
                f("original_id", "Link: the credited invoice id"),
                f("credit_invoice_id", "Link and answer: the draft credit invoice id"),
                f("move_id", "Link and answer: the draft reversing move id"),
                f("freed", "Link: the billed time entries the credit freed, comma separated; cancelling the draft credit invoice bills them to the invoice again"),
                f("ok", "Answer: whether the credit was built").kind(FieldKind::Bool),
                f("written", "Answer: whether anything was created").kind(FieldKind::Bool),
                f("net", "Answer: the credit invoice total in minor units (negative)").kind(FieldKind::Number),
                f("lines", "Answer: the move lines: account, debit, credit, tax_id"),
                f("freed_entries", "Answer: how many billed time entries were freed").kind(FieldKind::Number),
                f("notes", "Answer: remarks (a list)"),
            ],
            commands: vec![CommandDef::new(
                "create",
                "Credit a posted invoice (invoice) that has a move from invoice_posting.create_move: creates a draft credit invoice with negated unit prices and a draft reversing move, and frees time entries the invoice billed. Post the credit invoice first and then its entry. Refused in words when the invoice is not posted, has no move, is itself a credit note or already has a credit. dry_run writes nothing. An agent may only dry-run. UNVERIFIED against Swedish rules",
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

fn int(f: &Fields, k: &str) -> i64 {
    f.get(k).and_then(J::as_i64).unwrap_or(0)
}

#[derive(Default)]
pub struct Input {
    pub invoice: String,
    pub date: String,
}

/// A planned reversing move line (debit and credit already swapped).
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub account_id: String,
    pub label: String,
    pub debit: i64,
    pub credit: i64,
    pub tax_id: Option<String>,
    /// The line of the invoice's entry that this one takes back.
    pub of_line: String,
}

pub struct CreditLine {
    pub product_id: String,
    pub description: String,
    pub quantity: i64,
    pub unit_price_minor: i64,
}

pub struct Planned {
    pub original_id: String,
    pub reference: String,
    pub party_id: String,
    pub currency: String,
    pub sale_order_id: String,
    pub our_reference: String,
    pub their_reference: String,
    pub vat_percent: String,
    pub customer_address: String,
    pub journal_id: String,
    pub date: String,
    pub invoice_lines: Vec<CreditLine>,
    pub net: i64,
    pub lines: Vec<Line>,
    /// The `time_billing` rows that billed the invoice, as (row id, entry id).
    pub time_links: Vec<(String, String)>,
    /// Links of an earlier credit that no longer counts, to delete.
    pub dead_links: Vec<String>,
    pub notes: Vec<String>,
}

fn find(
    b: &dyn Backend,
    model: &str,
    field: &str,
    value: &str,
) -> Result<Vec<(String, Fields)>, String> {
    if value.is_empty() {
        return Ok(Vec::new());
    }
    b.find(model, field, &J::from(value))
        .map_err(|e| e.to_string())
}

fn get(b: &dyn Backend, model: &str, id: &str) -> Result<Option<Fields>, String> {
    b.get(model, id).map_err(|e| e.to_string())
}

/// The credit link that makes `iid` a credit note, as (row id, row).
pub(crate) fn link_of_note(b: &dyn Backend, iid: &str) -> Result<Option<(String, Fields)>, String> {
    Ok(find(b, MODEL, "credit_invoice_id", iid)?.into_iter().next())
}

/// The state of the invoice `id`, None when it is gone.
fn invoice_state(b: &dyn Backend, id: &str) -> Result<Option<String>, String> {
    Ok(get(b, "invoice", id)?.map(|f| text(&f, "state")))
}

/// The number of the credit note that takes the invoice `iid` back, when one does.
pub(crate) fn credit_of_original(b: &dyn Backend, iid: &str) -> Result<Option<String>, String> {
    for (_, link) in find(b, MODEL, "original_id", iid)? {
        if credit_stands(b, &link)? {
            return Ok(Some(number_of(b, &text(&link, "credit_invoice_id"))?));
        }
    }
    Ok(None)
}

/// Whether the entry `mid` is a draft that the import of open-accounting-sweden carried from a
/// draft there (`obop import oas --drafts`): working state, never in the books.
fn carried_draft(b: &dyn Backend, mid: &str) -> Result<bool, String> {
    Ok(get(b, "accounting_move", mid)?.is_some_and(|m| {
        text(&m, "state") == "draft" && text(&m, "reference").starts_with("OAS-DRAFT-")
    }))
}

/// Whether a line of the entry `credit` settles an item of the entry `mid`.
fn takes_back(b: &dyn Backend, credit: &str, mid: &str) -> Result<bool, String> {
    for (_, line) in find(b, "accounting_move_line", "move_id", credit)? {
        let sold = text(&line, "settles_line_id");
        if !sold.is_empty()
            && get(b, "accounting_move_line", &sold)?.is_some_and(|l| text(&l, "move_id") == mid)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Ledger messages may name posted invoices. Never identify a private draft
/// by its id (or a number assigned by an import) in an accounting refusal.
fn number_of(b: &dyn Backend, id: &str) -> Result<String, String> {
    Ok(get(b, "invoice", id)?
        .filter(|f| text(f, "state") == "posted")
        .map(|f| text(&f, "number"))
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "[unavailable]".to_string()))
}

/// Build the plan. Reads only; every refusal is in words.
pub fn plan(env: Env<'_>, p: &Principal, i: &Input) -> Result<Planned, String> {
    if !p.allows(GROUP) || !p.allows(LEDGER) {
        return Err(format!(
            "crediting an invoice needs the {GROUP} and {LEDGER} groups (an agent needs them in its scopes)"
        ));
    }
    let b = env.store.backend();
    let list = |m: &str| -> Result<Vec<(String, Fields)>, String> {
        b.list(m).map_err(|e| {
            format!("cannot read {m}: {e} (are the invoicing module and the accounting package installed?)")
        })
    };
    if i.invoice.is_empty() {
        return Err("invoice is required (its id or number)".into());
    }
    let actor = Actor::of(p);
    let invoices = list("invoice")?;
    let hits: Vec<_> = invoices
        .iter()
        .filter(|(id, f)| *id == i.invoice || text(f, "number") == i.invoice)
        .filter(|(id, _)| env.d.record_visible(env.store, &actor, "invoice", id))
        .collect();
    let (iid, inv) = match hits.as_slice() {
        [(id, f)] => (id.clone(), f.clone()),
        [] => {
            return Err(format!(
                "no invoice {:?} (give its id or number)",
                i.invoice
            ));
        }
        _ => return Err(format!("invoice {:?} is ambiguous: give its id", i.invoice)),
    };
    let links = list(MODEL)?;
    if links
        .iter()
        .any(|(_, f)| text(f, "credit_invoice_id") == iid)
    {
        return Err("a credit invoice cannot be credited".into());
    }
    let state = text(&inv, "state");
    if state != "posted" {
        return Err(format!(
            "the invoice is {state}; only a posted invoice can be credited"
        ));
    }
    // An earlier credit counts while its credit invoice or its entry does.
    let mut dead_links = Vec::new();
    for (lid, f) in links.iter().filter(|(_, f)| text(f, "original_id") == iid) {
        let note = invoice_state(&*b, &text(f, "credit_invoice_id"))?;
        if note.is_some_and(|s| s != "cancelled") {
            return Err(
                "this invoice already has a credit invoice; one invoice gets one (nothing was written)"
                    .into(),
            );
        }
        let mid = text(f, "move_id");
        if !mid.is_empty() && entry_stands(&*b, &mid)? {
            return Err(format!(
                "the credit invoice of this invoice was cancelled, but its entry {mid} still stands in the books; cancel it, or reverse it and post the opposite entry (nothing was written)"
            ));
        }
        dead_links.push(lid.clone());
    }
    let mid = list("invoice_posting")?
        .into_iter()
        .find(|(_, f)| text(f, "invoice_id") == iid)
        .map(|(_, f)| text(&f, "move_id"))
        .ok_or("the invoice has no ledger move (invoice_posting.create_move); there is nothing to reverse")?;
    let mv = list("accounting_move")?
        .into_iter()
        .find(|(id, _)| *id == mid)
        .map(|(_, f)| f)
        .ok_or_else(|| format!("the move {mid} of the invoice no longer exists"))?;
    match text(&mv, "state").as_str() {
        "cancelled" => {
            return Err(format!(
                "the move {mid} of the invoice is cancelled; nothing to reverse"
            ));
        }
        // What was reversed is not in the books to credit again.
        "reversed" => {
            return Err(format!(
                "the move {mid} of the invoice was reversed; nothing to reverse (once the opposite entry is posted, book the invoice again and credit that)"
            ));
        }
        _ => {}
    }
    // The credit is booked in the period in which it is made, never back in the invoice's.
    let date = if i.date.is_empty() {
        let (today, booked) = (env.d.today(), text(&mv, "date"));
        if booked > today { booked } else { today }
    } else {
        i.date.clone()
    };
    if crate::sie::from_iso(&date).is_none() {
        return Err("date must be YYYY-MM-DD".into());
    }
    if let Some(name) = closed_period(&*b, &date) {
        return Err(format!(
            "the date {date} is in the closed period {name}; an entry cannot be made there (give another date; nothing was written)"
        ));
    }
    let mut lines = Vec::new();
    for (of_line, f) in list("accounting_move_line")? {
        if text(&f, "move_id") != mid {
            continue;
        }
        let tax = text(&f, "tax_id");
        lines.push(Line {
            account_id: text(&f, "account_id"),
            label: text(&f, "label"),
            debit: int(&f, "credit"),
            credit: int(&f, "debit"),
            tax_id: (!tax.is_empty()).then_some(tax),
            of_line,
        });
    }
    if lines.is_empty() {
        return Err(format!("the move {mid} has no lines; nothing to reverse"));
    }
    let mut invoice_lines = Vec::new();
    let mut net = 0i64;
    for (_, f) in list("invoice_line")? {
        if text(&f, "invoice_id") != iid {
            continue;
        }
        let q = int(&f, "quantity");
        let neg = int(&f, "unit_price_minor")
            .checked_neg()
            .ok_or("a unit price overflows")?;
        net = net
            .checked_add(q.checked_mul(neg).ok_or("a line amount overflows")?)
            .ok_or("the total overflows")?;
        invoice_lines.push(CreditLine {
            product_id: text(&f, "product_id"),
            description: text(&f, "description"),
            quantity: q,
            unit_price_minor: neg,
        });
    }
    if invoice_lines.is_empty() {
        return Err("the invoice has no lines; nothing to credit".into());
    }
    let time_links: Vec<(String, String)> = list("time_billing")
        .unwrap_or_default()
        .into_iter()
        .filter(|(_, f)| text(f, "invoice_id") == iid)
        .map(|(id, f)| {
            let entry = text(&f, "entry_id");
            let entry = if entry.is_empty() { id.clone() } else { entry };
            (id, entry)
        })
        .collect();
    let number = text(&inv, "number");
    let reference = if number.is_empty() {
        iid.clone()
    } else {
        number
    };
    let mut notes = vec![
        "UNVERIFIED: nothing is checked against Swedish credit note rules or the VAT act; both documents are drafts".into(),
        "post the credit invoice first, then its entry".into(),
    ];
    if !time_links.is_empty() {
        notes.push(format!(
            "{} billed time entries are freed and can be billed again",
            time_links.len()
        ));
    }
    Ok(Planned {
        original_id: iid,
        reference,
        party_id: text(&inv, "party_id"),
        currency: text(&inv, "currency"),
        sale_order_id: text(&inv, "sale_order_id"),
        our_reference: text(&inv, "our_reference"),
        their_reference: text(&inv, "their_reference"),
        vat_percent: text(&inv, "vat_percent"),
        customer_address: text(&inv, "customer_address"),
        journal_id: text(&mv, "journal_id"),
        date,
        invoice_lines,
        net,
        lines,
        time_links,
        dead_links,
        notes,
    })
}

/// What was made.
pub struct Made {
    pub credit_invoice_id: String,
    pub move_id: String,
    pub freed: usize,
}

/// Plan, and unless `dry_run` create the credit invoice, the reversing move, the link and free
/// the time entries, as the caller.
pub fn create(
    env: Env<'_>,
    p: &Principal,
    i: &Input,
    dry_run: bool,
) -> Result<(Planned, Option<Made>), String> {
    if dry_run {
        return Ok((plan(env, p, i)?, None));
    }
    // Under the write lock, so that nothing comes between the checks and the write.
    env.d.serialized(|| {
        let pl = plan(env, p, i)?;
        let made = write(env, p, &pl)?;
        Ok((pl, Some(made)))
    })?
}

/// Write the credit invoice, its lines, the reversing move, its lines, the link and the freed
/// time in one batch, with every check of a create but the pick filters of copied references.
fn write(env: Env<'_>, p: &Principal, pl: &Planned) -> Result<Made, String> {
    let (cid, mid) = (new_id(), new_id());
    let mut inv = json!({});
    for (k, v) in [
        ("party_id", &pl.party_id),
        ("currency", &pl.currency),
        ("sale_order_id", &pl.sale_order_id),
        ("our_reference", &pl.our_reference),
        ("their_reference", &pl.their_reference),
        ("vat_percent", &pl.vat_percent),
        ("customer_address", &pl.customer_address),
        ("issue_date", &pl.date),
    ] {
        if !v.is_empty() {
            inv[k] = json!(v);
        }
    }
    let mut records = vec![("invoice", cid.clone(), Value::from_json(&inv))];
    for l in &pl.invoice_lines {
        let mut f = json!({"invoice_id": cid, "description": l.description,
            "quantity": l.quantity, "unit_price_minor": l.unit_price_minor});
        if !l.product_id.is_empty() {
            f["product_id"] = json!(l.product_id);
        }
        records.push(("invoice_line", new_id(), Value::from_json(&f)));
    }
    let mut mv = json!({"journal_id": pl.journal_id, "date": pl.date,
        "reference": format!("Credit {}", pl.reference),
        "narration": format!("Credit note for customer invoice {}", pl.reference)});
    if !pl.party_id.is_empty() {
        mv["partner_id"] = json!(pl.party_id);
    }
    records.push(("accounting_move", mid.clone(), Value::from_json(&mv)));
    // Each line of the invoice's entry and the credit's line that takes it back.
    let mut taken_back = Vec::new();
    for l in &pl.lines {
        let mut f = json!({"move_id": mid, "account_id": l.account_id, "label": l.label,
            "debit": l.debit, "credit": l.credit});
        if let Some(t) = &l.tax_id {
            f["tax_id"] = json!(t);
        }
        let id = new_id();
        taken_back.push((l.of_line.clone(), id.clone()));
        records.push(("accounting_move_line", id, Value::from_json(&f)));
    }

    let mut extra: Vec<Op> = pl
        .dead_links
        .iter()
        .map(|id| Op::Delete {
            model: MODEL.into(),
            id: id.clone(),
        })
        .collect();
    let freed: Vec<&str> = pl.time_links.iter().map(|(_, e)| e.as_str()).collect();
    extra.push(Op::Insert {
        model: MODEL.into(),
        id: pl.original_id.clone(),
        fields: fields(
            json!({"original_id": pl.original_id, "credit_invoice_id": cid,
            "move_id": mid, "freed": freed.join(",")}),
        ),
    });
    extra.push(Op::Merge {
        model: "invoice".into(),
        id: cid.clone(),
        patch: fields(json!({"credit_of": pl.original_id})),
    });
    // The credit's lines and the lines they take back are no open items while it stands (D123):
    // the status of the credit's entry is then kept on the line taken back.
    for (original, credit) in taken_back {
        extra.push(Op::Merge {
            model: "accounting_move_line".into(),
            id: credit.clone(),
            patch: fields(json!({"settles_line_id": original})),
        });
        extra.push(Op::Merge {
            model: "accounting_move_line".into(),
            id: original,
            patch: fields(json!({"credited_by_line_id": credit, "credited_state": "draft"})),
        });
    }
    extra.extend(pl.time_links.iter().map(|(id, _)| Op::Delete {
        model: "time_billing".into(),
        id: id.clone(),
    }));

    // What the original invoice and its entry name already.
    let mut kept: Vec<(&str, &str)> = vec![
        ("party", &pl.party_id),
        ("sale_order", &pl.sale_order_id),
        ("accounting_journal", &pl.journal_id),
    ];
    kept.extend(
        pl.invoice_lines
            .iter()
            .map(|l| ("product", l.product_id.as_str())),
    );
    for l in &pl.lines {
        kept.push(("accounting_account", &l.account_id));
        if let Some(t) = &l.tax_id {
            kept.push(("accounting_tax", t));
        }
    }
    env.d
        .create_copy_checked(env.store, p, &records, extra, &kept)
        .map_err(|e| format!("the credit was refused and nothing was written: {e}"))?;
    Ok(Made {
        credit_invoice_id: cid,
        move_id: mid,
        freed: pl.time_links.len(),
    })
}

fn new_id() -> String {
    uuid::Uuid::now_v7().to_string()
}

fn fields(v: J) -> Fields {
    match v {
        J::Object(m) => m.into_iter().collect(),
        _ => Fields::new(),
    }
}

// ---- the documents of a credit stay tied -------------------------------------------------------

/// The named inputs of a call.
type Args = BTreeMap<String, Value>;

fn map_of(input: &Value) -> Option<&Args> {
    match input {
        Value::Map(x) => Some(x),
        _ => None,
    }
}

fn given(x: &Args, k: &str) -> String {
    match x.get(k) {
        Some(Value::Text(t)) => t.to_string(),
        _ => String::new(),
    }
}

/// Whether the call gives `k` another value than `stored` has (empty and unset are the same).
fn differs(x: &Args, stored: &Fields, k: &str) -> bool {
    let empty = |v: &J| v.is_null() || v.as_str() == Some("");
    x.get(k).is_some_and(|v| {
        let (new, old) = (v.to_json(), stored.get(k).unwrap_or(&J::Null));
        new != *old && !(empty(&new) && empty(old))
    })
}

/// The link of a credit note that is not posted yet.
fn draft_note(b: &dyn Backend, iid: &str) -> Result<Option<(String, Fields)>, String> {
    if invoice_state(b, iid)?.as_deref() != Some("draft") {
        return Ok(None);
    }
    link_of_note(b, iid)
}

/// The sum of the line amounts of an invoice.
fn lines_total(b: &dyn Backend, iid: &str) -> Result<i64, String> {
    find(b, "invoice_line", "invoice_id", iid)?
        .iter()
        .try_fold(0i64, |sum, (_, f)| {
            let amount = match f.get("amount_minor").and_then(J::as_i64) {
                Some(a) => a,
                None => int(f, "quantity")
                    .checked_mul(int(f, "unit_price_minor"))
                    .ok_or("a line amount overflows")?,
            };
            sum.checked_add(amount)
                .ok_or_else(|| "the total overflows".to_string())
        })
}

/// Whether the credit note still says what invoice `original` says, negated.
fn matches(b: &dyn Backend, home: &str, note: &str, original: &str) -> Result<bool, String> {
    let currency = |id: &str| -> Result<String, String> {
        let c = get(b, "invoice", id)?
            .map(|f| text(&f, "currency"))
            .unwrap_or_default();
        Ok(if c.is_empty() { home.to_string() } else { c })
    };
    Ok(
        lines_total(b, original)?.checked_neg() == Some(lines_total(b, note)?)
            && currency(note)? == currency(original)?,
    )
}

/// The debit and credit totals of an entry.
fn totals(b: &dyn Backend, mid: &str) -> Result<(i128, i128), String> {
    Ok(find(b, "accounting_move_line", "move_id", mid)?
        .iter()
        .fold((0, 0), |(d, c), (_, f)| {
            (
                d + i128::from(int(f, "debit")),
                c + i128::from(int(f, "credit")),
            )
        }))
}

fn note_posting(b: &dyn Backend, home: &str, iid: &str) -> Result<(), String> {
    let Some((_, link)) = draft_note(b, iid)? else {
        return Ok(());
    };
    let original = text(&link, "original_id");
    if !matches(b, home, iid, &original)? {
        return Err(format!(
            "the credit note no longer matches invoice {}; cancel it and credit the invoice again",
            number_of(b, &original)?
        ));
    }
    let mid = text(&link, "move_id");
    if !mid.is_empty() && !entry_stands(b, &mid)? {
        return Err(
            "the entry of this credit note was cancelled or is gone; cancel the credit note and credit the invoice again".into(),
        );
    }
    Ok(())
}

fn note_update(b: &dyn Backend, home: &str, x: &Args) -> Result<(), String> {
    let id = given(x, "id");
    if draft_note(b, &id)?.is_none() {
        return Ok(());
    }
    let stored = get(b, "invoice", &id)?.unwrap_or_default();
    if ["party_id", "currency", "sale_order_id"]
        .iter()
        .any(|k| differs(x, &stored, k))
    {
        return Err(
            "a credit note keeps the customer, currency and order of the invoice it credits (nothing was written)".into(),
        );
    }
    if x.get("state") == Some(&Value::text("posted")) {
        note_posting(b, home, &id)?;
    }
    Ok(())
}

const LINES_FIXED: &str = "the lines of a credit note follow the invoice it credits and cannot be changed; cancel the credit note and credit the invoice again (nothing was written)";

fn line_create(b: &dyn Backend, _: &str, x: &Args) -> Result<(), String> {
    match draft_note(b, &given(x, "invoice_id"))? {
        Some(_) => Err(LINES_FIXED.into()),
        None => Ok(()),
    }
}

fn on_credit(b: &dyn Backend, x: &Args) -> Result<bool, String> {
    let Some(line) = get(b, "invoice_line", &given(x, "id"))? else {
        return Ok(false);
    };
    // Only the stored parent matters for deletion. Never consult another draft
    // named in a stray invoice_id on a delete request.
    Ok(draft_note(b, &text(&line, "invoice_id"))?.is_some())
}

fn line_update(b: &dyn Backend, _: &str, x: &Args) -> Result<(), String> {
    let stored = get(b, "invoice_line", &given(x, "id"))?.unwrap_or_default();
    let changes = ["invoice_id", "product_id", "quantity", "unit_price_minor"]
        .iter()
        .any(|k| differs(x, &stored, k));
    match changes && (on_credit(b, x)? || draft_note(b, &given(x, "invoice_id"))?.is_some()) {
        true => Err(LINES_FIXED.into()),
        false => Ok(()),
    }
}

fn line_delete(b: &dyn Backend, _: &str, x: &Args) -> Result<(), String> {
    match on_credit(b, x)? {
        true => Err(LINES_FIXED.into()),
        false => Ok(()),
    }
}

fn note_delete(b: &dyn Backend, x: &Args) -> Result<(), String> {
    match draft_note(b, &given(x, "id"))? {
        Some(_) => Err(
            "cancel the credit note instead; that also cancels its draft entry (nothing was deleted)".into(),
        ),
        None => Ok(()),
    }
}

/// Cancel a draft credit note: its draft entry is cancelled with it, its link goes and the time it
/// freed is billed to the invoice again. Refused when the entry is posted or the time was billed
/// again meanwhile.
fn cancel_note(
    env: Env<'_>,
    p: &Principal,
    input: &Value,
    run: &dyn Fn(&Value) -> Result<Value, String>,
) -> Result<Value, String> {
    let id = map_of(input).map(|x| given(x, "id")).unwrap_or_default();
    // The linked journal entry can change before the generated cancel runs.
    // Check access first, even on an implicit cancellation through update.
    if !env
        .d
        .record_visible(env.store, &Actor::of(p), "invoice", &id)
    {
        return Err(obop_commands::errors::no_record("invoice", &id));
    }
    let b = env.store.backend();
    let Some((lid, link)) = draft_note(&*b, &id)? else {
        return run(input);
    };
    let original = text(&link, "original_id");
    let mid = text(&link, "move_id");
    let entry = if mid.is_empty() {
        None
    } else {
        get(&*b, "accounting_move", &mid)?
    };
    let state = entry.as_ref().map(|f| text(f, "state")).unwrap_or_default();
    if entry.is_some() && state != "draft" && entry_stands(&*b, &mid)? {
        return Err(
            "the entry of this credit note is posted; reverse it and post the opposite entry first"
                .into(),
        );
    }
    let mut ops = vec![Op::Delete {
        model: MODEL.into(),
        id: lid,
    }];
    for e in text(&link, "freed").split(',').filter(|e| !e.is_empty()) {
        let again = fields(json!({"entry_id": e, "invoice_id": original}));
        match get(&*b, "time_billing", e)? {
            None => ops.push(Op::Insert {
                model: "time_billing".into(),
                id: e.to_string(),
                fields: again,
            }),
            Some(row) if text(&row, "invoice_id") != original => {
                let other = text(&row, "invoice_id");
                if invoice_state(&*b, &other)?.is_some_and(|s| s != "cancelled") {
                    return Err(format!(
                        "the time invoice {} billed is billed again on invoice {}; cancel that invoice first",
                        number_of(&*b, &original)?,
                        number_of(&*b, &other)?
                    ));
                }
                ops.push(Op::Patch {
                    model: "time_billing".into(),
                    id: e.to_string(),
                    patch: again,
                    expect: vec![("invoice_id".into(), J::from(other))],
                });
            }
            Some(_) => {}
        }
    }
    drop(b);
    // The entry first: if the note's cancel fails afterwards, the note can be cancelled again.
    if state == "draft" {
        call(
            env,
            &booker(p),
            "accounting_move.cancel",
            json!({"id": mid}),
        )?;
    }
    let out = run(input)?;
    env.store
        .backend()
        .apply_checked(&ops)
        .map_err(|e| format!("the credit note is cancelled, but its link was not removed: {e}"))?;
    Ok(out)
}

/// May the entry `mid` of a credit note be posted: after its note, and after the entry it takes
/// back, which it mirrors.
fn credit_entry_posting(b: &dyn Backend, home: &str, mid: &str) -> Result<(), String> {
    for (lid, link) in find(b, MODEL, "move_id", mid)? {
        let note = text(&link, "credit_invoice_id");
        // A link of an import records what the other system booked.
        if lid == note {
            continue;
        }
        let original = text(&link, "original_id");
        match invoice_state(b, &note)?.as_deref() {
            Some("posted") => {}
            Some("draft") => {
                return Err(format!(
                    "this entry takes back invoice {} for a credit note that is not posted; post the credit note first",
                    number_of(b, &original)?
                ));
            }
            _ => {
                return Err(
                    "the credit note of this entry was cancelled or is gone; cancel this entry instead".into(),
                );
            }
        }
        if !matches(b, home, &note, &original)? {
            return Err(format!(
                "credit note {} does not match invoice {}, so its entry is not posted; correct the books with an entry of your own",
                number_of(b, &note)?,
                number_of(b, &original)?
            ));
        }
        let gone = || -> Result<String, String> {
            Ok(format!(
                "the sale of invoice {} is not in the books any more; cancel this entry instead",
                number_of(b, &original)?
            ))
        };
        let Some((_, posting)) = link_of(b, &original)? else {
            return Err(gone()?);
        };
        let sale = text(&posting, "move_id");
        match get(b, "accounting_move", &sale)?
            .map(|f| text(&f, "state"))
            .as_deref()
        {
            Some("posted") => {}
            Some("draft") => {
                return Err(format!(
                    "post the entry of invoice {} first; a credit takes back only a sale that is in the books",
                    number_of(b, &original)?
                ));
            }
            _ => return Err(gone()?),
        }
        let (debit, credit) = totals(b, &sale)?;
        if totals(b, mid)? != (credit, debit) {
            return Err(format!(
                "this entry does not take back the entry of invoice {}: its debit and credit totals differ",
                number_of(b, &original)?
            ));
        }
    }
    Ok(())
}

/// Whether the credit of `link` (a row of this model) still takes its invoice back: its credit
/// note stands, or its entry does.
pub(crate) fn credit_stands(b: &dyn Backend, link: &Fields) -> Result<bool, String> {
    let note = invoice_state(b, &text(link, "credit_invoice_id"))?;
    if note.is_some_and(|s| s != "cancelled") {
        return Ok(true);
    }
    let mid = text(link, "move_id");
    Ok(!mid.is_empty() && entry_stands(b, &mid)?)
}

/// May the entry `mid` be reversed or cancelled: not while a credit takes it back.
fn entry_withdrawal(b: &dyn Backend, mid: &str) -> Result<(), String> {
    for (_, posting) in find(b, "invoice_posting", "move_id", mid)? {
        let original = text(&posting, "invoice_id");
        for (lid, link) in find(b, MODEL, "original_id", &original)? {
            // A link of an import records what the other system booked, and keeps only an entry
            // whose items its own entry takes back. A draft of the import was never in the books,
            // so withdrawing it takes nothing out.
            if lid == text(&link, "credit_invoice_id")
                && (carried_draft(b, mid)? || !takes_back(b, &text(&link, "move_id"), mid)?)
            {
                continue;
            }
            let taken = text(&link, "move_id");
            if taken.is_empty() || !entry_stands(b, &taken)? {
                continue;
            }
            let note = text(&link, "credit_invoice_id");
            match invoice_state(b, &note)?.as_deref() {
                Some("posted") => {
                    return Err(format!(
                        "credit note {} takes this entry back already, so it is neither reversed nor cancelled",
                        number_of(b, &note)?
                    ));
                }
                Some("draft") => {
                    return Err(
                        "a draft credit note takes this entry back already; cancel the credit note first".into(),
                    );
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// May the entry `mid` be cancelled: not the entry of a posted credit note, which nothing could
/// make again.
fn credit_entry_cancel(b: &dyn Backend, mid: &str) -> Result<(), String> {
    for (lid, link) in find(b, MODEL, "move_id", mid)? {
        let note = text(&link, "credit_invoice_id");
        // A draft of an import was never in the books; nothing has to make it again.
        if lid == note && carried_draft(b, mid)? {
            continue;
        }
        if invoice_state(b, &note)?.as_deref() == Some("posted") {
            return Err(format!(
                "this is the entry of credit note {}; it cannot be cancelled while the note stands",
                number_of(b, &note)?
            ));
        }
    }
    Ok(())
}

/// The guards and wrappers that keep a credit note, its entry and the entry it takes back tied.
fn tie(d: &Arc<Dispatcher>, store: &Store) {
    type Check = fn(&dyn Backend, &str, &Args) -> Result<(), String>;
    let checks: [(&str, Check); 5] = [
        ("invoice.post", |b, home, x| {
            note_posting(b, home, &given(x, "id"))
        }),
        ("invoice.update", note_update),
        ("invoice_line.create", line_create),
        ("invoice_line.update", line_update),
        ("invoice_line.delete", line_delete),
    ];
    for (command, check) in checks {
        let (st, dw) = (store.clone(), Arc::downgrade(d));
        d.add_guard(
            "invoicing",
            command,
            true,
            Box::new(move |p, input| {
                if let (Some(x), Some(d)) = (map_of(input), dw.upgrade()) {
                    // Let the ordinary reference check answer for missing and hidden
                    // parents alike. The credit-note guard would reveal their kind.
                    let parent = given(x, "invoice_id");
                    if matches!(command, "invoice_line.create" | "invoice_line.update")
                        && !parent.is_empty()
                        && !d.record_visible(&st, &Actor::of(p), "invoice", &parent)
                    {
                        return Ok(Verdict::default());
                    }
                    check(&*st.backend(), &d.currency(), x)?;
                }
                Ok(Verdict::default())
            }),
        );
    }
    // Ahead of the generated guard, which would name the lines the note cannot lose.
    let (st, dw) = (store.clone(), Arc::downgrade(d));
    d.prepend_guard(
        "invoicing",
        "invoice.delete",
        true,
        Box::new(move |p, input| {
            if let Some(x) = map_of(input)
                && let Some(d) = dw.upgrade()
                && d.record_visible(&st, &Actor::of(p), "invoice", &given(x, "id"))
            {
                note_delete(&*st.backend(), x)?;
            }
            Ok(Verdict::default())
        }),
    );
    let (st, dw) = (store.clone(), Arc::downgrade(d));
    d.around(
        "invoice.cancel",
        Box::new(move |p, input, run| {
            let d = dw.upgrade().ok_or("the dispatcher is gone")?;
            d.serialized(|| cancel_note(Env { d: &d, store: &st }, p, input, run))?
        }),
    );
    type EntryCheck = fn(&dyn Backend, &str, &str) -> Result<(), String>;
    let entries: [(&str, EntryCheck); 3] = [
        ("accounting_move.post", credit_entry_posting),
        ("accounting_move.reverse", |b, _, mid| {
            entry_withdrawal(b, mid)
        }),
        ("accounting_move.cancel", |b, _, mid| {
            credit_entry_cancel(b, mid)?;
            entry_withdrawal(b, mid)
        }),
    ];
    for (command, check) in entries {
        let (st, dw) = (store.clone(), Arc::downgrade(d));
        d.around(
            command,
            Box::new(move |_, input, run| {
                let d = dw.upgrade().ok_or("the dispatcher is gone")?;
                d.serialized(|| {
                    if let Some(x) = map_of(input) {
                        check(&*st.backend(), &d.currency(), &given(x, "id"))?;
                    }
                    run(input)
                })?
            }),
        );
    }
}

pub fn register(d: &Arc<Dispatcher>, store: &Store) {
    let m = module();
    tie(d, store);
    let (weak, st): (Weak<Dispatcher>, Store) = (Arc::downgrade(d), store.clone());
    d.register_with_actor(
        &m,
        MODEL,
        "create",
        Box::new(move |input| {
            let Value::Map(map) = input else {
                return Err("invoice is required".into());
            };
            let s = |k: &str| match map.get(k) {
                Some(Value::Text(t)) => t.clone(),
                _ => String::new(),
            };
            let dry = crate::sie::yes_no(map.get("dry_run"), "dry_run")?;
            let a = Actor::from_input(input);
            if a.agent && !dry {
                return Err(
                    "an agent may only dry-run the credit (dry_run=true); ask the person to run it"
                        .into(),
                );
            }
            let groups: Vec<&str> = a.groups.iter().map(String::as_str).collect();
            let p = Principal::user(&a.caller, &groups);
            let d = weak.upgrade().ok_or("the dispatcher is gone")?;
            let inp = Input {
                invoice: s("invoice"),
                date: s("date"),
            };
            let (pl, made) = create(Env { d: &d, store: &st }, &p, &inp, dry)?;
            let lines = pl
                .lines
                .iter()
                .map(|l| {
                    Value::map([
                        ("account_id", Value::text(&l.account_id)),
                        ("debit", Value::Int(l.debit)),
                        ("credit", Value::Int(l.credit)),
                        ("tax_id", Value::text(l.tax_id.as_deref().unwrap_or(""))),
                    ])
                })
                .collect();
            let mut out = vec![
                ("ok", Value::Bool(true)),
                ("written", Value::Bool(!dry)),
                ("net", Value::Int(pl.net)),
                ("lines", Value::List(lines)),
                (
                    "notes",
                    Value::List(pl.notes.iter().map(|s| Value::text(s)).collect()),
                ),
            ];
            if let Some(m) = made {
                out.push(("credit_invoice_id", Value::text(&m.credit_invoice_id)));
                out.push(("move_id", Value::text(&m.move_id)));
                out.push(("freed_entries", Value::Int(m.freed as i64)));
            }
            Ok(Value::Map(
                out.into_iter().map(|(k, v)| (k.to_string(), v)).collect(),
            ))
        }),
    );
}
