//! The typed commands `bank_matching.suggest` and `bank_matching.book` (docs/spec/accounting-se.md
//! section 2, stage 7, and section 7.1).
//!
//! `suggest` is read only: for each unmatched bank statement line (`accounting_bank_statement_line`,
//! not yet linked) it lists the posted customer invoices whose amount equals the line's amount
//! exactly, and says whether the invoice number appears in the bank's label. The invoice amount is
//! the total debit of the invoice's own move (`invoice_posting`, gross) when there is one that
//! stands, otherwise the sum of the invoice lines (net, no VAT known). Integer minor units,
//! no floats, no fuzzy matching. Only money in (a positive line) is matched to a customer invoice.
//!
//! The books are kept in the instance currency and nothing is converted (D122): a transaction of a
//! bank journal in another currency is not booked here, and an invoice or an item in another
//! currency is not offered or paid. A payment that settles an open item is booked to the account
//! of that item (a receivable or payable account, or one that is reconciled).
//!
//! `book` writes a DRAFT `accounting_move` in the line's bank journal: the bank account (the
//! `bank_account` input or the journal's `default_account_id`) against the `counter_account` you
//! name, debit for money in and credit for money out, and a link row (bank line id, move id,
//! invoice id) so a line is booked once and an invoice is matched once. Posting stays
//! `accounting_move.post` (`accounting.approver` and a person's approval); an agent may only
//! dry-run. No account is built in (D34), nothing is checked against Swedish bookkeeping rules,
//! and the bank line's own `state` is not changed. The link row's id is the bank line's id, so a
//! line gets one booking even when two runs race; `get` reads it.
//!
//! An entry line belongs to one bank transaction: `match`, `reconcile`, `book` and an edit of
//! `settles_line_id` refuse an item that another transaction pays or is matched to, or that is the
//! bank side of another one's booking. A create is not screened, so that an import stays possible:
//! what it says it pays is checked when the transaction is booked, matched or reconciled, and only
//! saying it does not keep a booked transaction from the bank side of its own booking.
//!
//! `unbook` takes a booking back in one batch of the store (docs/ISSUES.md Q11): the draft move is
//! cancelled, the bank line is unmatched (its `settles_line_id`, and its `move_line_id` when that
//! is a line of the move, are emptied) and the link row is deleted, so the invoice can be paid
//! again. An entry that was reversed and offset is left as it is and the booking is taken back the
//! same way. A posted move is refused (reverse it first), and so is a reconciled bank line and a
//! draft move dated in a closed period. A draft move is not cancelled under another transaction
//! that is matched or reconciled to one of its lines, or pays one while it is matched, reconciled
//! or booked. The checks and the write are one step under the write lock.

use crate::invoice_credit::credit_stands;
use crate::invoice_posting::{closed_period, entry_stands, foreign};
use crate::sie::{Env, call};
use crate::vat_text::{amount, say};
use obop_commands::{Actor, Dispatcher, Principal, Store, Value};
use obop_registry::{CommandDef, FieldDef, FieldKind, ModelDef, Module};
use obop_storage::{Fields, Op};
use obop_types::DataClass;
use serde_json::{Value as J, json};
use std::sync::{Arc, Weak};

const MODEL: &str = "bank_matching";
const GROUP: &str = "accounting.user";
const MAX_LINES: usize = 200;

pub fn module() -> Module {
    let f = |name, description| FieldDef::new(name, description, DataClass::None, false, GROUP);
    let fin =
        |name, description| FieldDef::new(name, description, DataClass::Financial, false, GROUP);
    Module {
        id: "se_bank_matching".into(),
        name: "Bank matching".into(),
        description:
            "Suggests matches of bank lines to posted invoices and books a line as a draft move"
                .into(),
        models: vec![ModelDef {
            name: MODEL,
            description: "`suggest` lists, read only, the posted customer invoices that match each unmatched bank statement line by exact amount; `book` books one line as a DRAFT `accounting_move` (bank account against a counter account you name). Rows of this model are the link from a bank line to its move (one each). Needs the accounting package. UNVERIFIED: nothing is checked against Swedish bookkeeping rules",
            read_group: GROUP,
            write_group: GROUP,
            access: None,
            fields: vec![
                f(
                    "bank_line",
                    "Input: the id of the bank statement line (suggest: optional, restricts to that line)",
                ),
                f(
                    "invoice",
                    "Input, book: the id or number of the posted invoice the line pays; its amount must equal the line",
                ),
                f(
                    "counter_account",
                    "Input, book: the id or code of the account booked against the bank account. A payment that settles an open item is booked to the account of that item: the default then, and no other is accepted",
                ),
                f(
                    "bank_account",
                    "Input, book, optional: the id or code of the bank account; default is the journal's default_account_id",
                ),
                f(
                    "date",
                    "Input, book, optional: the accounting date YYYY-MM-DD; default is the line's date",
                ),
                f("dry_run", "Input, book: only show the lines, write nothing")
                    .kind(FieldKind::Bool),
                f("bank_line_id", "Link: the bank statement line id"),
                f(
                    "invoice_id",
                    "Link: the invoice id, empty when the line was booked without one",
                ),
                f("move_id", "Link and answer: the draft move id"),
                f("booked", "Answer, get: whether the line has a booking").kind(FieldKind::Bool),
                f(
                    "undoable",
                    "Answer, get: whether unbook would take the booking back",
                )
                .kind(FieldKind::Bool),
                f("move_state", "Answer, get: the state of the move"),
                f(
                    "move_cancelled",
                    "Answer, unbook: whether the draft move was cancelled",
                )
                .kind(FieldKind::Bool),
                f(
                    "unmatched",
                    "Answer, unbook: whether the bank line went back to unmatched",
                )
                .kind(FieldKind::Bool),
                f(
                    "freed_item",
                    "Answer, unbook: the journal item the line no longer settles",
                ),
                f("ok", "Answer: whether the command worked").kind(FieldKind::Bool),
                f("written", "Answer: whether the move was created").kind(FieldKind::Bool),
                fin("amount", "Answer: the line amount in minor units").kind(FieldKind::Number),
                f(
                    "suggestions",
                    "Answer, suggest: one entry per unmatched line with its candidate invoices",
                ),
                f(
                    "lines",
                    "Answer, book: the move lines: account, debit, credit",
                ),
                f("notes", "Answer: remarks (a list)"),
            ],
            commands: vec![
                CommandDef::new(
                    "suggest",
                    "Read only: for each unmatched bank statement line that is not yet booked (or for bank_line), list the posted invoices whose amount equals the line exactly and say whether the invoice number appears in the bank's label. Money in only. Writes nothing. UNVERIFIED",
                    GROUP,
                ),
                CommandDef::new(
                    "get",
                    "The booking of a bank statement line (bank_line): booked, and when it is booked invoice_id, move_id and the move's state",
                    GROUP,
                ),
                CommandDef::new(
                    "unbook",
                    "Take back the booking of a bank statement line (bank_line) in one step: the draft move is cancelled, the line is unmatched and no longer settles an item, and the link is deleted, so the invoice can be paid again. A move that was reversed and whose opposite entry is posted stays as it is. Refused when the move is posted (reverse it and post the opposite entry first), the line is reconciled or a draft move is in a closed period. dry_run writes nothing; an agent may only dry-run",
                    GROUP,
                ),
                CommandDef::new(
                    "book",
                    "Book a bank statement line (bank_line) as a draft accounting move in its journal: the bank account (bank_account or the journal's default account) against counter_account; optional invoice (posted, same amount) is linked and its party set. Refused in words when an input is missing, the line is not unmatched, or the line or invoice is already linked. dry_run shows the lines and writes nothing. An agent may only dry-run. The move stays a draft: posting needs accounting.approver and approval. UNVERIFIED",
                    GROUP,
                ),
            ],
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

fn list(env: Env<'_>, m: &str) -> Result<Vec<(String, Fields)>, String> {
    env.store.backend().list(m).map_err(|e| {
        format!(
            "cannot read {m}: {e} (are the invoicing module and the accounting package installed?)"
        )
    })
}

fn need(p: &Principal) -> Result<(), String> {
    if p.allows(GROUP) {
        Ok(())
    } else {
        Err(format!(
            "bank matching needs the {GROUP} group (an agent needs it in its scopes)"
        ))
    }
}

/// A posted invoice and the amount a payment would have to equal.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub invoice_id: String,
    pub number: String,
    pub amount: i64,
    /// `move` (gross from the invoice's ledger move) or `net_of_lines` (no move, no VAT known).
    pub basis: &'static str,
    /// The account of the invoice's receivable item, which its payment is booked to (empty when
    /// no item is known).
    pub account_id: String,
}

/// The ledger move of an invoice that still stands (`invoice_posting` links the two, see
/// `entry_stands`), with its state.
fn live_move(
    env: Env<'_>,
    posting: &[(String, Fields)],
    invoice_id: &str,
) -> Result<Option<(String, String)>, String> {
    let b = env.store.backend();
    for (_, l) in posting
        .iter()
        .filter(|(_, l)| text(l, "invoice_id") == invoice_id)
    {
        let mid = text(l, "move_id");
        if entry_stands(&*b, &mid)? {
            let state = b
                .get("accounting_move", &mid)
                .map_err(|e| e.to_string())?
                .map(|m| text(&m, "state"))
                .unwrap_or_default();
            return Ok(Some((mid, state)));
        }
    }
    Ok(None)
}

/// The status of the entry the invoice is booked with (its `invoice_posting` row), or "".
fn booked_entry_state(
    env: Env<'_>,
    posting: &[(String, Fields)],
    invoice_id: &str,
) -> Result<String, String> {
    let b = env.store.backend();
    for (_, l) in posting
        .iter()
        .filter(|(_, l)| text(l, "invoice_id") == invoice_id)
    {
        let mv = b
            .get("accounting_move", &text(l, "move_id"))
            .map_err(|e| e.to_string())?;
        if let Some(mv) = mv {
            return Ok(text(&mv, "state"));
        }
    }
    Ok(String::new())
}

/// Whether the invoice is a credit note. The customer owes nothing on it, also when it has an entry
/// of its own in `invoice_posting`, as an imported one has.
fn credit_note(invoice_id: &str, invoice: &Fields, credits: &[(String, Fields)]) -> bool {
    !text(invoice, "credit_of").is_empty()
        || credits
            .iter()
            .any(|(_, l)| text(l, "credit_invoice_id") == invoice_id)
}

/// Whether a credit still takes the invoice back.
fn credited(env: Env<'_>, credits: &[(String, Fields)], invoice_id: &str) -> Result<bool, String> {
    let b = env.store.backend();
    for (_, link) in credits
        .iter()
        .filter(|(_, l)| text(l, "original_id") == invoice_id)
    {
        if credit_stands(&*b, link)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The receivable item of an invoice: the one debit line of its ledger move `m`. None when the
/// move has more than one debit line.
fn receivable_item(mlines: &[(String, Fields)], m: &str) -> Option<String> {
    let debits: Vec<&String> = mlines
        .iter()
        .filter(|(_, l)| text(l, "move_id") == m && int(l, "debit") > 0)
        .map(|(id, _)| id)
        .collect();
    match debits.as_slice() {
        [one] => Some((*one).clone()),
        _ => None,
    }
}

/// The account of an item a payment settles: a line of an entry that stands, in the books'
/// currency, on a receivable or payable account or one that is reconciled. An invoice's own
/// receivable line (`of_invoice`) counts wherever the invoice was booked. The item of an invoice
/// that is paid already, or that is in another currency, is refused when it is picked by itself.
fn open_item_account(
    env: Env<'_>,
    item: &str,
    home: &str,
    of_invoice: bool,
) -> Result<String, String> {
    let b = env.store.backend();
    let get = |m: &str, id: &str| b.get(m, id).map_err(|e| e.to_string());
    let line = get("accounting_move_line", item)?
        .ok_or_else(|| format!("no journal item {item:?} to settle (nothing was written)"))?;
    let mv = get("accounting_move", &text(&line, "move_id"))?.unwrap_or_default();
    if matches!(text(&mv, "state").as_str(), "cancelled" | "reversed") {
        return Err(
            "the item to settle belongs to a cancelled or reversed entry (nothing was written)"
                .into(),
        );
    }
    let journal = get("accounting_journal", &text(&mv, "journal_id"))?;
    if let Some(c) = journal.as_ref().and_then(|j| foreign(j, home)) {
        return Err(format!(
            "the item to settle is in {c} and this payment in {home}; a payment is matched in one currency only (nothing was written)"
        ));
    }
    let account = text(&line, "account_id");
    if !of_invoice {
        // The invoice this entry books, if it books one.
        let invoice = b
            .find(
                "invoice_posting",
                "move_id",
                &J::from(text(&line, "move_id")),
            )
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(|(_, l)| text(&l, "invoice_id"))
            .next();
        if let Some(iid) = invoice {
            let inv = get("invoice", &iid)?.unwrap_or_default();
            if let Some(c) = foreign(&inv, home) {
                return Err(format!(
                    "the invoice is in {c} and this payment in {home}; a payment is matched in one currency only (nothing was written)"
                ));
            }
            for (_, paid) in b
                .find(MODEL, "invoice_id", &J::from(iid.as_str()))
                .map_err(|e| e.to_string())?
            {
                if entry_stands(&*b, &text(&paid, "move_id"))? {
                    return Err(
                        "this invoice is already matched to a bank line (nothing was written)"
                            .into(),
                    );
                }
            }
        }
        let a = get("accounting_account", &account)?.unwrap_or_default();
        let kind = text(&a, "account_type");
        if kind != "asset_receivable"
            && kind != "liability_payable"
            && a.get("reconcile") != Some(&J::Bool(true))
        {
            return Err(format!(
                "the account {} keeps no open items to pay: only items on receivable, payable and reconciled accounts are settled (nothing was written)",
                text(&a, "code")
            ));
        }
    }
    Ok(account)
}

/// The contact of the journal item `item`: its own, else its entry's; empty when it has none.
fn contact_of(env: Env<'_>, item: &str) -> Result<String, String> {
    let b = env.store.backend();
    let get = |m: &str, id: &str| b.get(m, id).map_err(|e| e.to_string());
    let line = get("accounting_move_line", item)?.unwrap_or_default();
    let own = text(&line, "partner_id");
    if !own.is_empty() {
        return Ok(own);
    }
    let mv = get("accounting_move", &text(&line, "move_id"))?.unwrap_or_default();
    Ok(text(&mv, "partner_id"))
}

/// The items bank transactions already settle (`accounting_bank_statement_line.settles_line_id`),
/// each with the transaction that settles it.
fn settled_items(env: Env<'_>) -> Result<Vec<(String, String)>, String> {
    Ok(list(env, "accounting_bank_statement_line")?
        .into_iter()
        .map(|(id, f)| (text(&f, "settles_line_id"), id))
        .filter(|(item, _)| !item.is_empty())
        .collect())
}

/// The items matched and reconciled transactions are matched to (`move_line_id`; one left on an
/// unmatched transaction holds nothing).
fn matched_items(env: Env<'_>) -> Result<Vec<String>, String> {
    Ok(list(env, "accounting_bank_statement_line")?
        .into_iter()
        .filter(|(_, f)| text(f, "state") != "unmatched")
        .map(|(_, f)| text(&f, "move_line_id"))
        .filter(|item| !item.is_empty())
        .collect())
}

/// The posted invoices that are not yet linked to a bank line and whose receivable item no bank
/// transaction settles or is matched to, with their amounts.
pub fn candidates(env: Env<'_>) -> Result<Vec<Candidate>, String> {
    let taken: Vec<String> = list(env, MODEL)?
        .iter()
        .map(|(_, f)| text(f, "invoice_id"))
        .filter(|s| !s.is_empty())
        .collect();
    let settled = settled_items(env)?;
    let matched = matched_items(env)?;
    let mlines = list(env, "accounting_move_line")?;
    let posting = list(env, "invoice_posting").unwrap_or_default();
    let credits = list(env, "invoice_credit").unwrap_or_default();
    let ilines = list(env, "invoice_line")?;
    let home = env.d.currency();
    let mut out = Vec::new();
    for (id, inv) in list(env, "invoice")? {
        // Nothing is converted, so an invoice in another currency than the books is not paid here.
        if text(&inv, "state") != "posted" || taken.contains(&id) || foreign(&inv, &home).is_some()
        {
            continue;
        }
        // A credit note and what is credited are not owed, and an invoice whose entry was reversed
        // takes no payment until it is booked again.
        if credit_note(&id, &inv, &credits)
            || credited(env, &credits, &id)?
            || booked_entry_state(env, &posting, &id)? == "reversed"
        {
            continue;
        }
        let entry = live_move(env, &posting, &id)?;
        let item = entry
            .as_ref()
            .and_then(|(m, _)| receivable_item(&mlines, m));
        if item
            .as_ref()
            .is_some_and(|item| settled.iter().any(|(s, _)| s == item) || matched.contains(item))
        {
            continue;
        }
        let account_id = item
            .and_then(|item| mlines.iter().find(|(id, _)| *id == item))
            .map(|(_, l)| text(l, "account_id"))
            .unwrap_or_default();
        let (amount, basis) = match entry {
            Some((m, _)) => (
                mlines
                    .iter()
                    .filter(|(_, l)| text(l, "move_id") == m)
                    .try_fold(0i64, |a, (_, l)| a.checked_add(int(l, "debit")))
                    .ok_or("a move total overflows")?,
                "move",
            ),
            None => (
                ilines
                    .iter()
                    .filter(|(_, l)| text(l, "invoice_id") == id)
                    .try_fold(0i64, |a, (_, l)| {
                        let q = l.get("quantity").and_then(J::as_i64).unwrap_or(0);
                        let u = l.get("unit_price_minor").and_then(J::as_i64).unwrap_or(0);
                        let v = match l.get("amount_minor").and_then(J::as_i64) {
                            Some(v) => v,
                            None => q.checked_mul(u)?,
                        };
                        a.checked_add(v)
                    })
                    .ok_or("an invoice total overflows")?,
                "net_of_lines",
            ),
        };
        if amount > 0 {
            out.push(Candidate {
                invoice_id: id,
                number: text(&inv, "number"),
                amount,
                basis,
                account_id,
            });
        }
    }
    Ok(out)
}

/// Whether `number` appears in `label`, ignoring case; an empty number never matches.
pub fn mentions(label: &str, number: &str) -> bool {
    !number.is_empty() && label.to_lowercase().contains(&number.to_lowercase())
}

/// One unmatched line and its candidates (the flag: the invoice number is in the label).
pub struct Suggestion {
    pub bank_line_id: String,
    pub date: String,
    pub label: String,
    pub amount: i64,
    pub matches: Vec<(Candidate, bool)>,
}

/// Read only. Matches come with the reference ones first, then by invoice number.
pub fn suggest(env: Env<'_>, p: &Principal, only: &str) -> Result<Vec<Suggestion>, String> {
    need(p)?;
    let linked: Vec<String> = list(env, MODEL)?
        .iter()
        .map(|(_, f)| text(f, "bank_line_id"))
        .collect();
    let cands = candidates(env)?;
    let home = env.d.currency();
    let other_currency: Vec<String> = list(env, "accounting_journal")?
        .into_iter()
        .filter(|(_, j)| foreign(j, &home).is_some())
        .map(|(id, _)| id)
        .collect();
    let mut lines = list(env, "accounting_bank_statement_line")?;
    lines.sort_by(|a, b| (text(&a.1, "date"), &a.0).cmp(&(text(&b.1, "date"), &b.0)));
    if !only.is_empty() && !lines.iter().any(|(id, _)| id == only) {
        return Err(format!("no bank statement line {only:?} (give its id)"));
    }
    let mut out = Vec::new();
    for (id, f) in lines {
        if (!only.is_empty() && id != only)
            || text(&f, "state") != "unmatched"
            || linked.contains(&id)
        {
            continue;
        }
        let amount = int(&f, "amount");
        let label = text(&f, "label");
        let mut matches: Vec<(Candidate, bool)> =
            if amount > 0 && !other_currency.contains(&text(&f, "journal_id")) {
                cands
                    .iter()
                    .filter(|c| c.amount == amount)
                    .map(|c| (c.clone(), mentions(&label, &c.number)))
                    .collect()
            } else {
                Vec::new()
            };
        matches.sort_by(|a, b| {
            (!a.1, &a.0.number, &a.0.invoice_id).cmp(&(!b.1, &b.0.number, &b.0.invoice_id))
        });
        out.push(Suggestion {
            bank_line_id: id,
            date: text(&f, "date"),
            label,
            amount,
            matches,
        });
        if out.len() >= MAX_LINES {
            break;
        }
    }
    Ok(out)
}

/// Inputs of `book` as given.
#[derive(Default)]
pub struct Input {
    pub bank_line: String,
    pub invoice: String,
    pub counter_account: String,
    pub bank_account: String,
    pub date: String,
}

/// A planned move line.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub account_id: String,
    pub account: String,
    pub label: String,
    pub debit: i64,
    pub credit: i64,
}

/// What `book` would write.
pub struct Planned {
    pub bank_line_id: String,
    pub invoice_id: String,
    pub party_id: String,
    pub journal_id: String,
    pub date: String,
    pub reference: String,
    pub amount: i64,
    pub lines: Vec<Line>,
    pub notes: Vec<String>,
    /// The invoice's receivable item that the bank line is to settle (empty: none known).
    pub settles_line_id: String,
    /// The item the booked counter line pays: that one, or the one the bank line names already
    /// (empty: none).
    pub pays_line_id: String,
}

fn pick(rows: &[(String, Fields)], what: &str, key: &str) -> Result<(String, Fields), String> {
    if key.is_empty() {
        return Err(format!("{what} is required"));
    }
    let hits: Vec<_> = rows
        .iter()
        .filter(|(id, f)| id == key || text(f, "code") == key)
        .collect();
    match hits.as_slice() {
        [(id, f)] => Ok((id.clone(), f.clone())),
        [] => Err(format!("no {what} {key:?} (give its id or code)")),
        _ => Err(format!("{what} {key:?} is ambiguous: give its id")),
    }
}

/// Build the plan. Reads only; every refusal is in words.
pub fn plan(env: Env<'_>, p: &Principal, i: &Input) -> Result<Planned, String> {
    need(p)?;
    if i.bank_line.is_empty() {
        return Err("bank_line is required (the id of the bank statement line)".into());
    }
    let (lid, line) = list(env, "accounting_bank_statement_line")?
        .into_iter()
        .find(|(id, _)| *id == i.bank_line)
        .ok_or_else(|| format!("no bank statement line {:?} (give its id)", i.bank_line))?;
    let state = text(&line, "state");
    if state != "unmatched" {
        return Err(format!(
            "the bank line is {state}; only an unmatched line is booked"
        ));
    }
    let links = list(env, MODEL)?;
    if links.iter().any(|(_, f)| text(f, "bank_line_id") == lid) {
        return Err(
            "this bank line already has a move; one line gets one (nothing was written)".into(),
        );
    }
    let amount = int(&line, "amount");
    if amount == 0 {
        return Err("the bank line has no amount; nothing to book".into());
    }
    let date = if i.date.is_empty() {
        text(&line, "date")
    } else {
        i.date.clone()
    };
    if crate::sie::from_iso(&date).is_none() {
        return Err("date must be YYYY-MM-DD (the line has none, so give one)".into());
    }
    let journal_id = text(&line, "journal_id");
    let journals = list(env, "accounting_journal")?;
    let journal = journals
        .iter()
        .find(|(id, _)| *id == journal_id)
        .map(|(_, f)| f.clone())
        .ok_or("the bank line's journal does not exist")?;
    // The books are kept in the instance currency and nothing is converted.
    let home = env.d.currency();
    if let Some(c) = foreign(&journal, &home) {
        return Err(format!(
            "the bank journal {} is in {c} and the books are kept in {home}; amounts are not converted, so book this transaction by hand in {home} (nothing was written)",
            text(&journal, "code")
        ));
    }
    let accounts = list(env, "accounting_account")?;
    let bank_key = if i.bank_account.is_empty() {
        text(&journal, "default_account_id")
    } else {
        i.bank_account.clone()
    };
    if bank_key.is_empty() {
        return Err("the journal has no default_account_id and no bank_account was given".into());
    }
    let (bank_id, bank) = pick(&accounts, "bank_account", &bank_key)?;
    let own = text(&line, "settles_line_id");
    // Set for an invoice that is not in the ledger: no receivable was debited for it.
    let mut unbooked = false;
    let mut party_id = String::new();
    let mut invoice_id = String::new();
    let mut settles_line_id = String::new();
    let mut notes = vec!["UNVERIFIED: nothing is checked against Swedish bookkeeping rules; the move is a draft, posting needs accounting.approver and the bank line itself is left as it is".to_string()];
    if !i.invoice.is_empty() {
        let invs = list(env, "invoice")?;
        let hits: Vec<_> = invs
            .iter()
            .filter(|(id, f)| *id == i.invoice || text(f, "number") == i.invoice)
            .filter(|(id, f)| {
                text(f, "state") == "posted"
                    || env
                        .d
                        .record_visible(env.store, &obop_commands::Actor::of(p), "invoice", id)
            })
            .collect();
        let (iid, inv) = match hits.as_slice() {
            [h] => (h.0.clone(), h.1.clone()),
            [] => {
                return Err(format!(
                    "no invoice {:?} (give its id or number)",
                    i.invoice
                ));
            }
            _ => return Err(format!("invoice {:?} is ambiguous: give its id", i.invoice)),
        };
        if amount < 0 {
            return Err("a customer invoice is paid by money in; this line is money out".into());
        }
        if links.iter().any(|(_, f)| text(f, "invoice_id") == iid) {
            return Err(
                "this invoice is already matched to a bank line (nothing was written)".into(),
            );
        }
        if let Some(c) = foreign(&inv, &home) {
            return Err(format!(
                "the invoice is in {c} and this payment in {home}; a payment is matched in one currency only (nothing was written)"
            ));
        }
        let posting = list(env, "invoice_posting").unwrap_or_default();
        let credits = list(env, "invoice_credit").unwrap_or_default();
        if credit_note(&iid, &inv, &credits) {
            return Err(
                "this is a credit note: the customer owes nothing on it, so no money in pays it (nothing was written)"
                    .into(),
            );
        }
        if credited(env, &credits, &iid)? {
            return Err(say(
                [
                    "the invoice was credited, so nothing is owed on it (nothing was written)",
                    "Die Rechnung wurde gutgeschrieben, daher ist darauf nichts mehr offen (nichts wurde gespeichert)",
                    "la facture a été créditée, plus rien n'est donc dû (rien n'a été écrit)",
                    "fakturę skorygowano, więc nic nie pozostaje do zapłaty (nic nie zapisano)",
                    "lasku on hyvitetty, joten siitä ei ole enää mitään maksettavaa (mitään ei kirjattu)",
                    "fakturan är krediterad, så inget återstår att betala (inget sparades)",
                    "la factura está abonada, así que no queda nada por pagar (no se ha escrito nada)",
                ],
                &[],
            ));
        }
        let entry = live_move(env, &posting, &iid)?;
        if entry.as_ref().is_some_and(|(_, state)| state == "reversed") {
            return Err(
                "the invoice's entry was reversed and its opposite entry is not posted yet; post it before matching a payment (nothing was written)"
                    .into(),
            );
        }
        if booked_entry_state(env, &posting, &iid)? == "reversed" {
            return Err(say(
                [
                    "the invoice's entry was reversed; book the invoice again before matching a payment (nothing was written)",
                    "Die Buchung der Rechnung wurde storniert; buchen Sie die Rechnung erneut, bevor Sie eine Zahlung zuordnen (nichts wurde gespeichert)",
                    "l'écriture de la facture a été extournée ; comptabilisez de nouveau la facture avant de rapprocher un paiement (rien n'a été écrit)",
                    "zapis faktury wystornowano; zaksięguj fakturę ponownie, zanim dopasujesz płatność (nic nie zapisano)",
                    "laskun tosite on vastakirjattu; kirjaa lasku uudelleen ennen maksun kohdistamista (mitään ei kirjattu)",
                    "fakturans verifikation är återförd; bokför fakturan igen innan du matchar en betalning (inget sparades)",
                    "el asiento de la factura está revertido; contabilice de nuevo la factura antes de conciliar un pago (no se ha escrito nada)",
                ],
                &[],
            ));
        }
        let mlines = list(env, "accounting_move_line")?;
        let item = entry.and_then(|(m, _)| receivable_item(&mlines, &m));
        if let Some(item) = item {
            if let Some((_, by)) = settled_items(env)?
                .into_iter()
                .find(|(s, by)| *s == item && *by != lid)
            {
                return Err(format!(
                    "the invoice's receivable item is already paid by bank transaction {by} (nothing was written)"
                ));
            }
            if !own.is_empty() && own != item {
                return Err(
                    "the bank line already settles another item; undo that first (nothing was written)"
                        .into(),
                );
            }
            // Asked here: the candidates below leave a held item's invoice out, in other words.
            free_for(env, &item, &lid)?;
            settles_line_id = item;
        }
        let c = candidates(env)?
            .into_iter()
            .find(|c| c.invoice_id == iid)
            .ok_or_else(|| {
                format!(
                    "the invoice is {}; only a posted invoice with an amount is matched",
                    text(&inv, "state")
                )
            })?;
        if c.amount != amount {
            return Err(format!(
                "the invoice amount {} differs from the bank line {amount} (minor units); only an exact match is booked",
                c.amount
            ));
        }
        unbooked = c.basis != "move";
        party_id = text(&inv, "party_id");
        invoice_id = iid;
    }
    // A payment that settles an item is booked to the account of that item, so that the item is
    // paid where it was owed.
    let target = if settles_line_id.is_empty() {
        // An item the bank line names by itself is held by no other transaction either.
        if !own.is_empty() {
            free_for(env, &own, &lid)?;
        }
        own
    } else {
        settles_line_id.clone()
    };
    let item_account = match target.is_empty() {
        true => None,
        false => Some(open_item_account(
            env,
            &target,
            &home,
            !settles_line_id.is_empty(),
        )?),
    };
    // The contact of a payment of an open item is the item's, when no invoice names one.
    if party_id.is_empty() && !target.is_empty() {
        party_id = contact_of(env, &target)?;
    }
    let ctr_key = match &item_account {
        Some(a) if i.counter_account.is_empty() => a.clone(),
        _ => i.counter_account.clone(),
    };
    let (ctr_id, ctr) = pick(&accounts, "counter_account", &ctr_key)?;
    if bank_id == ctr_id {
        return Err("counter_account is the bank account; name the other side".into());
    }
    if let Some(a) = item_account.as_ref().filter(|a| **a != ctr_id) {
        let code = accounts
            .iter()
            .find(|(id, _)| id == a)
            .map(|(_, f)| text(f, "code"))
            .unwrap_or_default();
        return Err(format!(
            "this payment settles an item on account {code}, so it is booked to that account (nothing was written)"
        ));
    }
    // An account closed to new postings takes only the payment of an item already on it.
    let closed = |f: &Fields| f.get("deprecated") == Some(&J::Bool(true));
    for (id, account) in [(&bank_id, &bank), (&ctr_id, &ctr)] {
        if closed(account) && item_account.as_ref() != Some(id) {
            return Err(closed_to_postings(&text(account, "code")));
        }
    }
    if unbooked {
        // No receivable was ever debited for an invoice that is not in the ledger: crediting one
        // with its payment would leave a credit that matches nothing, while the revenue and the
        // VAT are never booked.
        if text(&ctr, "account_type") == "asset_receivable" {
            return Err(format!(
                "the invoice is not in the ledger yet (it has no move), so no receivable was booked for it and {} cannot be credited with its payment; book the invoice first (invoice_posting.create_move) and match its receivable item, or book the payment to a revenue account (nothing was written)",
                text(&ctr, "code")
            ));
        }
        notes.push("the invoice has no ledger move (invoice_posting.create_move), so its amount is the net of its lines; choose the counter account with that in mind".into());
    }
    let abs = amount.checked_abs().ok_or("the amount overflows")?;
    let label = text(&line, "label");
    let (bd, bc, cd, cc) = if amount > 0 {
        (abs, 0, 0, abs)
    } else {
        (0, abs, abs, 0)
    };
    let lines = vec![
        Line {
            account_id: bank_id,
            account: text(&bank, "code"),
            label: label.clone(),
            debit: bd,
            credit: bc,
        },
        Line {
            account_id: ctr_id,
            account: text(&ctr, "code"),
            label: label.clone(),
            debit: cd,
            credit: cc,
        },
    ];
    Ok(Planned {
        bank_line_id: lid,
        invoice_id,
        party_id,
        journal_id,
        date,
        reference: label,
        amount,
        lines,
        notes,
        settles_line_id,
        pays_line_id: target,
    })
}

/// Plan, and unless `dry_run` write the draft move, its lines and the link as the caller.
pub fn book(
    env: Env<'_>,
    p: &Principal,
    i: &Input,
    dry_run: bool,
) -> Result<(Planned, Option<String>), String> {
    if dry_run {
        return Ok((plan(env, p, i)?, None));
    }
    // Under the write lock, so that nothing comes between the checks and the write.
    env.d.serialized(|| {
        let pl = plan(env, p, i)?;
        let mid = write_booking(env, p, &pl)?;
        Ok((pl, Some(mid)))
    })?
}

/// Write the draft move, its lines and the link of a plan in one transaction, with every check of
/// a create: a refusal leaves nothing behind, and no bulk limit is counted for the program's own
/// lines (they are not an import of the person's).
fn write_booking(env: Env<'_>, p: &Principal, pl: &Planned) -> Result<String, String> {
    // The invoice's receivable item is recorded on the bank line first, so that the item's own
    // proposal can no longer pay it a second time. The field is unique: a race is refused here,
    // before anything else is written.
    let settles = !pl.settles_line_id.is_empty()
        && list(env, "accounting_bank_statement_line")?
            .iter()
            .any(|(id, f)| {
                *id == pl.bank_line_id && text(f, "settles_line_id") != pl.settles_line_id
            });
    if settles {
        call(
            env,
            p,
            "accounting_bank_statement_line.update",
            json!({"id": pl.bank_line_id, "settles_line_id": pl.settles_line_id}),
        )?;
    }
    let undo = |env: Env<'_>| {
        if settles {
            let _ = call(
                env,
                p,
                "accounting_bank_statement_line.update",
                json!({"id": pl.bank_line_id, "settles_line_id": null}),
            );
        }
    };
    let mid = uuid::Uuid::now_v7().to_string();
    let mut mv = json!({"journal_id": pl.journal_id, "date": pl.date, "reference": pl.reference,
        "narration": "Bank statement line"});
    if !pl.party_id.is_empty() {
        mv["partner_id"] = json!(pl.party_id);
    }
    let mut records = vec![("accounting_move", mid.clone(), Value::from_json(&mv))];
    let ids: Vec<String> = pl
        .lines
        .iter()
        .map(|_| uuid::Uuid::now_v7().to_string())
        .collect();
    records.extend(pl.lines.iter().zip(&ids).map(|(l, id)| {
        let line = json!({"move_id": mid, "account_id": l.account_id, "label": l.label,
            "debit": l.debit, "credit": l.credit});
        ("accounting_move_line", id.clone(), Value::from_json(&line))
    }));
    // Keyed by the bank line: a line gets one move.
    let mut link = Fields::new();
    link.insert("bank_line_id".into(), J::from(pl.bank_line_id.as_str()));
    link.insert("invoice_id".into(), J::from(pl.invoice_id.as_str()));
    link.insert("move_id".into(), J::from(mid.as_str()));
    let mut extra = vec![Op::Insert {
        model: MODEL.into(),
        id: pl.bank_line_id.clone(),
        fields: link,
    }];
    // The other side of a payment pays the item: it is no open item of its own.
    if !pl.pays_line_id.is_empty()
        && let Some(counter) = ids.get(1)
    {
        let mut pays = Fields::new();
        pays.insert("settles_line_id".into(), J::from(pl.pays_line_id.as_str()));
        extra.push(Op::Merge {
            model: "accounting_move_line".into(),
            id: counter.clone(),
            patch: pays,
        });
    }
    // The side of the item being paid may stand on an account closed to new postings since (the
    // item is already there); that reference is kept.
    let accounts = list(env, "accounting_account").inspect_err(|_| undo(env))?;
    let kept: Vec<(&str, &str)> = accounts
        .iter()
        .filter(|(id, f)| {
            f.get("deprecated") == Some(&J::Bool(true))
                && pl.lines.iter().any(|l| l.account_id == *id)
        })
        .map(|(id, _)| ("accounting_account", id.as_str()))
        .collect();
    env.d
        .create_copy_checked(env.store, p, &records, extra, &kept)
        .inspect_err(|_| undo(env))?;
    Ok(mid)
}

fn closed_to_postings(code: &str) -> String {
    say(
        [
            "account {code} is closed to new postings; choose another account (nothing was written)",
            "Das Konto {code} ist für neue Buchungen gesperrt; wählen Sie ein anderes Konto (nichts wurde gespeichert)",
            "le compte {code} est fermé aux nouvelles écritures ; choisissez un autre compte (rien n'a été écrit)",
            "konto {code} jest zamknięte dla nowych zapisów; wybierz inne konto (nic nie zapisano)",
            "tili {code} on suljettu uusilta kirjauksilta; valitse toinen tili (mitään ei kirjattu)",
            "kontot {code} är stängt för nya bokningar; välj ett annat konto (inget sparades)",
            "la cuenta {code} está cerrada a nuevos asientos; elija otra cuenta (no se ha escrito nada)",
        ],
        &[("code", code)],
    )
}

/// The link row of a bank line.
fn link_of(env: Env<'_>, bank_line: &str) -> Result<Option<(String, Fields)>, String> {
    Ok(list(env, MODEL)?
        .into_iter()
        .find(|(_, f)| text(f, "bank_line_id") == bank_line))
}

/// What `unbook` does, as planned.
pub struct Unbooked {
    pub move_id: String,
    pub cancelled: bool,
    pub unmatched: bool,
    pub settled_item: String,
}

/// Take back the booking of a bank line in one batch of the store; with `dry_run` only say what
/// would be done.
pub fn unbook(
    env: Env<'_>,
    p: &Principal,
    bank_line: &str,
    dry_run: bool,
) -> Result<Unbooked, String> {
    need(p)?;
    if bank_line.is_empty() {
        return Err("bank_line is required: the id of the bank statement line".into());
    }
    // Under the write lock, as booking and matching are, so that no match or payment of a line
    // comes between the checks and the write.
    env.d.serialized(|| take_back(env, bank_line, dry_run))?
}

/// The checks and the write of [`unbook`].
fn take_back(env: Env<'_>, bank_line: &str, dry_run: bool) -> Result<Unbooked, String> {
    let b = env.store.backend();
    let line = b
        .get("accounting_bank_statement_line", bank_line)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("no bank statement line {bank_line:?}"))?;
    let Some((link_id, link)) = link_of(env, bank_line)? else {
        return Err("the bank line has no booking to take back (nothing was written)".into());
    };
    let state = text(&line, "state");
    if state == "reconciled" {
        return Err(
            "the bank line is reconciled and cannot be changed; nothing was written".into(),
        );
    }
    let mid = text(&link, "move_id");
    let mv = b.get("accounting_move", &mid).map_err(|e| e.to_string())?;
    let move_state = mv.as_ref().map(|f| text(f, "state")).unwrap_or_default();
    if move_state == "posted" {
        return Err(
            "the entry of this booking is posted; reverse it (accounting_move.reverse), post the opposite entry, then take the booking back (nothing was written)"
                .into(),
        );
    }
    if move_state == "reversed" && entry_stands(&*b, &mid)? {
        return Err(
            "the entry of this booking is reversed, but its opposite entry is not posted yet; post it, then take the booking back (nothing was written)"
                .into(),
        );
    }
    let date = mv.as_ref().map(|f| text(f, "date")).unwrap_or_default();
    if move_state == "draft" && closed_period(&*b, &date).is_some() {
        return Err(format!(
            "the entry is dated {date}, in a closed period, and cannot be cancelled (nothing was written)"
        ));
    }
    let move_lines: Vec<String> = list(env, "accounting_move_line")?
        .into_iter()
        .filter(|(_, f)| text(f, "move_id") == mid)
        .map(|(id, _)| id)
        .collect();
    let cancel = move_state == "draft";
    if cancel {
        used_by_another(env, &move_lines, bank_line)?;
    }
    let unmatch = state == "matched";
    let settled_item = text(&line, "settles_line_id");
    let out = Unbooked {
        move_id: mid.clone(),
        cancelled: cancel,
        unmatched: unmatch,
        settled_item: settled_item.clone(),
    };
    if dry_run {
        return Ok(out);
    }
    let mut ops = Vec::new();
    if cancel {
        let mut f = Fields::new();
        f.insert("state".into(), J::from("cancelled"));
        ops.push(obop_storage::Op::Merge {
            model: "accounting_move".into(),
            id: mid.clone(),
            patch: f,
        });
        // The lines keep the entry's status (D123); this batch writes past the engine.
        for line in &move_lines {
            let mut f = Fields::new();
            f.insert("entry_state".into(), J::from("cancelled"));
            ops.push(obop_storage::Op::Merge {
                model: "accounting_move_line".into(),
                id: line.clone(),
                patch: f,
            });
        }
    }
    let mut patch = Fields::new();
    if !settled_item.is_empty() {
        patch.insert("settles_line_id".into(), J::Null);
    }
    if move_lines.contains(&text(&line, "move_line_id")) {
        patch.insert("move_line_id".into(), J::Null);
    }
    if unmatch {
        patch.insert("state".into(), J::from("unmatched"));
    }
    if !patch.is_empty() {
        ops.push(obop_storage::Op::Merge {
            model: "accounting_bank_statement_line".into(),
            id: bank_line.to_string(),
            patch,
        });
    }
    ops.push(obop_storage::Op::Delete {
        model: MODEL.into(),
        id: link_id,
    });
    b.apply(&ops)
        .map_err(|e| format!("the booking could not be taken back (nothing was written): {e}"))?;
    Ok(out)
}

/// Refuse to cancel the draft entry with the lines `lines` under a transaction other than `own`,
/// whose booking it is: one matched or reconciled to a line of it, or one that pays a line of it
/// and is matched, reconciled or booked. One that is none of these only names the line.
fn used_by_another(env: Env<'_>, lines: &[String], own: &str) -> Result<(), String> {
    let b = env.store.backend();
    let others = |field: &str, line: &str| -> Result<Vec<(String, Fields)>, String> {
        let mut found = b
            .find(LINE_MODEL, field, &J::from(line))
            .map_err(|e| format!("cannot read {LINE_MODEL}: {e}"))?;
        found.retain(|(id, _)| id != own);
        Ok(found)
    };
    let matched = |f: &Fields| text(f, "state") != "unmatched";
    for line in lines {
        if others("move_line_id", line)?
            .iter()
            .any(|(_, f)| matched(f))
        {
            return Err(entry_matched());
        }
    }
    for line in lines {
        for (other, f) in others("settles_line_id", line)? {
            if matched(&f) || booking(env, &other)?.is_some() {
                return Err(entry_paid());
            }
        }
    }
    Ok(())
}

fn entry_matched() -> String {
    say(
        [
            "A bank transaction is matched to a line of this entry: undo its booking or the match first.",
            "Eine Banktransaktion ist einer Zeile dieser Buchung zugeordnet: Machen Sie zuerst ihre Buchung oder die Zuordnung rückgängig.",
            "Une transaction bancaire est rapprochée d’une ligne de cette écriture : annulez d’abord sa comptabilisation ou le rapprochement.",
            "Transakcja bankowa jest dopasowana do wiersza tego zapisu: najpierw cofnij jej księgowanie lub dopasowanie.",
            "Pankkitapahtuma on kohdistettu tämän tositteen riviin: kumoa ensin sen kirjaus tai kohdistus.",
            "En banktransaktion är matchad mot en rad i verifikationen: ångra först dess bokföring eller matchningen.",
            "Un movimiento bancario está emparejado con una línea de este asiento: deshaga primero su registro contable o el emparejamiento.",
        ],
        &[],
    )
}

fn entry_paid() -> String {
    say(
        [
            "Another bank transaction pays a line of this entry: undo its booking or the match first.",
            "Eine andere Banktransaktion bezahlt eine Zeile dieser Buchung: Machen Sie zuerst ihre Buchung oder die Zuordnung rückgängig.",
            "Une autre transaction bancaire règle une ligne de cette écriture : annulez d’abord sa comptabilisation ou le rapprochement.",
            "Inna transakcja bankowa opłaca wiersz tego zapisu: najpierw cofnij jej księgowanie lub dopasowanie.",
            "Toinen pankkitapahtuma maksaa tämän tositteen rivin: kumoa ensin sen kirjaus tai kohdistus.",
            "En annan banktransaktion betalar en rad i verifikationen: ångra först dess bokföring eller matchningen.",
            "Otro movimiento bancario paga una línea de este asiento: deshaga primero su registro contable o el emparejamiento.",
        ],
        &[],
    )
}

fn s(input: &Value, k: &str) -> String {
    match input {
        Value::Map(m) => match m.get(k) {
            Some(Value::Text(t)) => t.clone(),
            _ => String::new(),
        },
        _ => String::new(),
    }
}

// ---- what a matched or booked transaction keeps ------------------------------------------------

const LINE_MODEL: &str = "accounting_bank_statement_line";

fn row(env: Env<'_>, model: &str, id: &str) -> Result<Option<Fields>, String> {
    env.store
        .backend()
        .get(model, id)
        .map_err(|e| format!("cannot read {model}: {e}"))
}

/// The booking of a bank line while its entry stands.
fn booking(env: Env<'_>, bank_line: &str) -> Result<Option<Fields>, String> {
    let Some((_, link)) = link_of(env, bank_line)? else {
        return Ok(None);
    };
    Ok(entry_stands(&*env.store.backend(), &text(&link, "move_id"))?.then_some(link))
}

fn argument(input: &Value, name: &str) -> Option<String> {
    let v = s(input, name);
    (!v.is_empty()).then_some(v)
}

/// Match and reconcile: the entry line is the bank's side of this transaction, of the same amount,
/// that no other transaction holds, and neither does another one hold what this one says it pays;
/// reconciling wants the entry posted.
fn fits(env: Env<'_>, input: &Value, reconcile: bool) -> Result<(), String> {
    let Some(id) = argument(input, "id") else {
        return Ok(());
    };
    let Some(bank) = row(env, LINE_MODEL, &id)? else {
        return Ok(());
    };
    // Only match writes an item that comes with the call: reconcile judges the stored one.
    let item = argument(input, "move_line_id")
        .filter(|_| !reconcile)
        .unwrap_or_else(|| text(&bank, "move_line_id"));
    let Some(line) = row(env, "accounting_move_line", &item)? else {
        return Ok(());
    };
    let mid = text(&line, "move_id");
    let Some(entry) = row(env, "accounting_move", &mid)? else {
        return Ok(());
    };
    let state = text(&entry, "state");
    if state == "cancelled" || state == "reversed" {
        return Err(say(
            [
                "The entry of this journal item is cancelled or reversed: choose a line of an entry that stands.",
                "Die Buchung dieser Zeile ist storniert oder verworfen: Wählen Sie eine Zeile einer gültigen Buchung.",
                "L’écriture de cette ligne est annulée ou extournée : choisissez une ligne d’une écriture valable.",
                "Zapis tego wiersza jest anulowany lub stornowany: wybierz wiersz obowiązującego zapisu.",
                "Tämän rivin tosite on peruttu tai stornattu: valitse voimassa olevan tositteen rivi.",
                "Verifikationen för raden är makulerad eller återförd: välj en rad i en gällande verifikation.",
                "El asiento de esta línea está anulado o revertido: elija una línea de un asiento vigente.",
            ],
            &[],
        ));
    }
    if reconcile && state != "posted" {
        return Err(say(
            [
                "The entry of this journal item is not posted yet: post it before reconciling.",
                "Die Buchung dieser Zeile ist noch nicht gebucht: Buchen Sie sie vor dem Abgleich.",
                "L’écriture de cette ligne n’est pas encore comptabilisée : comptabilisez-la avant le pointage.",
                "Zapis tego wiersza nie jest jeszcze zaksięgowany: zaksięguj go przed uzgodnieniem.",
                "Tämän rivin tositetta ei ole vielä kirjattu: kirjaa se ennen täsmäytystä.",
                "Verifikationen för raden är inte bokförd än: bokför den före avstämningen.",
                "El asiento de esta línea aún no está contabilizado: contabilícelo antes de conciliar.",
            ],
            &[],
        ));
    }
    let home = env.d.currency();
    let currency = |journal: &str| -> Result<String, String> {
        let c = row(env, "accounting_journal", journal)?.map(|j| text(&j, "currency"));
        Ok(c.filter(|c| !c.is_empty()).unwrap_or_else(|| home.clone()))
    };
    let journal = text(&bank, "journal_id");
    if currency(&journal)? != currency(&text(&entry, "journal_id"))? {
        return Err(say(
            [
                "The transaction and the journal item are in different currencies, and amounts are not converted.",
                "Die Transaktion und die Buchungszeile haben verschiedene Währungen, und Beträge werden nicht umgerechnet.",
                "La transaction et la ligne d’écriture sont dans des devises différentes, et les montants ne sont pas convertis.",
                "Transakcja i wiersz zapisu są w różnych walutach, a kwoty nie są przeliczane.",
                "Tapahtuma ja tositerivi ovat eri valuutoissa, eikä summia muunneta.",
                "Transaktionen och verifikationsraden har olika valutor, och belopp räknas inte om.",
                "El movimiento y la línea del asiento están en monedas distintas y los importes no se convierten.",
            ],
            &[],
        ));
    }
    let wanted = int(&bank, "amount");
    let held = int(&line, "debit").saturating_sub(int(&line, "credit"));
    if held != wanted {
        return Err(say(
            [
                "The amounts differ: the transaction is {bank} and the journal item {item}. Only the same amount is matched.",
                "Die Beträge weichen ab: Die Transaktion ist {bank} und die Buchungszeile {item}. Zugeordnet wird nur der gleiche Betrag.",
                "Les montants diffèrent : la transaction vaut {bank} et la ligne d’écriture {item}. Seul un montant égal se rapproche.",
                "Kwoty się różnią: transakcja to {bank}, a wiersz zapisu {item}. Dopasować można tylko równą kwotę.",
                "Summat eroavat: tapahtuma on {bank} ja tositerivi {item}. Vain sama summa kohdistetaan.",
                "Beloppen skiljer sig: transaktionen är {bank} och verifikationsraden {item}. Bara samma belopp matchas.",
                "Los importes difieren: el movimiento es {bank} y la línea del asiento {item}. Solo se empareja el mismo importe.",
            ],
            &[("bank", &amount(wanted)), ("item", &amount(held))],
        ));
    }
    // The booking decided which side is the bank's: that line is then this transaction's own, and
    // any other line of its entry is an item like any other.
    let (booked, own_side) = match booking(env, &id)? {
        Some(link) if text(&link, "move_id") == mid => (true, bank_side(env, &bank, &line)?),
        Some(_) => {
            return Err(say(
                [
                    "This transaction is booked as another entry: match it to the bank line of that entry, or undo the booking first.",
                    "Diese Transaktion ist als andere Buchung erfasst: Ordnen Sie sie der Bankzeile jener Buchung zu oder machen Sie zuerst die Buchung rückgängig.",
                    "Cette transaction est comptabilisée par une autre écriture : rapprochez-la de la ligne bancaire de cette écriture, ou annulez d’abord la comptabilisation.",
                    "Ta transakcja jest zaksięgowana innym zapisem: dopasuj ją do wiersza bankowego tamtego zapisu albo najpierw cofnij księgowanie.",
                    "Tämä tapahtuma on kirjattu toisella tositteella: kohdista se sen tositteen pankkiriviin tai kumoa kirjaus ensin.",
                    "Transaktionen är bokförd som en annan verifikation: matcha den mot bankraden där eller ångra bokföringen först.",
                    "Este movimiento está contabilizado en otro asiento: emparéjelo con la línea bancaria de ese asiento o deshaga primero el registro contable.",
                ],
                &[],
            ));
        }
        None => {
            let own = row(env, "accounting_journal", &journal)?
                .map(|j| text(&j, "default_account_id"))
                .unwrap_or_default();
            let account = text(&line, "account_id");
            let on_bank = if own.is_empty() {
                row(env, "accounting_account", &account)?
                    .is_some_and(|a| text(&a, "account_type") == "asset_cash")
            } else {
                account == own
            };
            if !on_bank {
                return Err(say(
                    [
                        "Match the transaction to a line on its bank account. A payment of an open item is booked against it instead.",
                        "Ordnen Sie die Transaktion einer Zeile auf ihrem Bankkonto zu. Die Zahlung eines offenen Postens wird stattdessen gegen ihn gebucht.",
                        "Rapprochez la transaction d’une ligne de son compte bancaire. Le paiement d’un poste ouvert se comptabilise plutôt contre ce poste.",
                        "Dopasuj transakcję do wiersza na jej koncie bankowym. Płatność otwartej pozycji księguje się natomiast na tę pozycję.",
                        "Kohdista tapahtuma sen pankkitilin riviin. Avoimen erän maksu kirjataan sen sijaan erää vastaan.",
                        "Matcha transaktionen mot en rad på dess bankkonto. Betalningen av en öppen post bokförs i stället mot posten.",
                        "Empareje el movimiento con una línea de su cuenta bancaria. El pago de una partida abierta se contabiliza contra ella.",
                    ],
                    &[],
                ));
            }
            (false, false)
        }
    };
    // A transaction that pays the item holds it like one that is matched to it.
    if paid_by_another(env, &item, &id, own_side)? {
        return Err(already_paid());
    }
    free_for(env, &item, &id)?;
    // A create is not screened, so what this one says it pays is asked for here too.
    let pays = text(&bank, "settles_line_id");
    if !pays.is_empty() && pays != item && held_by_another(env, &pays, &id)?.is_some() {
        return Err(pays_a_held_item(booked));
    }
    Ok(())
}

/// Whether another transaction pays `item`. Nobody pays the bank side of a booking, so a payment
/// that is only named, as a create may name one, does not take a transaction's `own_side` from it:
/// there only a booked payment counts.
fn paid_by_another(env: Env<'_>, item: &str, id: &str, own_side: bool) -> Result<bool, String> {
    let payers = env
        .store
        .backend()
        .find(LINE_MODEL, "settles_line_id", &J::from(item))
        .map_err(|e| format!("cannot read {LINE_MODEL}: {e}"))?;
    for (other, _) in payers {
        if other != id && (!own_side || booking(env, &other)?.is_some()) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn already_matched() -> String {
    say(
        [
            "Another bank transaction is already matched to this journal item.",
            "Dieser Buchungszeile ist bereits eine andere Banktransaktion zugeordnet.",
            "Une autre transaction bancaire est déjà rapprochée de cette ligne d’écriture.",
            "Inna transakcja bankowa jest już dopasowana do tego wiersza zapisu.",
            "Toinen pankkitapahtuma on jo kohdistettu tähän tositeriviin.",
            "En annan banktransaktion är redan matchad mot den här verifikationsraden.",
            "Otro movimiento bancario ya está emparejado con esta línea del asiento.",
        ],
        &[],
    )
}

fn already_paid() -> String {
    say(
        [
            "Another bank transaction already pays this journal item.",
            "Eine andere Banktransaktion bezahlt diese Buchungszeile bereits.",
            "Une autre transaction bancaire règle déjà cette ligne d’écriture.",
            "Inna transakcja bankowa już opłaca ten wiersz zapisu.",
            "Toinen pankkitapahtuma maksaa jo tämän tositerivin.",
            "En annan banktransaktion betalar redan den här verifikationsraden.",
            "Otro movimiento bancario ya paga esta línea del asiento.",
        ],
        &[],
    )
}

/// What a transaction says it pays is another one's. A booked transaction cannot be edited, so it
/// is told to take its booking back instead. The words name the paying transaction: the step is
/// taken there, not on the one that holds the item.
fn pays_a_held_item(booked: bool) -> String {
    say(
        if booked {
            [
                "The journal item this transaction pays belongs to another bank transaction: use Undo booking on the paying transaction first.",
                "Die Buchungszeile, die diese Transaktion bezahlt, gehört zu einer anderen Banktransaktion: Nehmen Sie zuerst die zahlende Transaktion mit „Buchung rückgängig machen“ zurück.",
                "La ligne d’écriture réglée par cette transaction appartient à une autre transaction bancaire : utilisez d’abord « Annuler la comptabilisation » sur la transaction qui paie.",
                "Wiersz zapisu opłacany przez tę transakcję należy do innej transakcji bankowej: najpierw wycofaj płacącą transakcję przez „Cofnij księgowanie”.",
                "Tämän tapahtuman maksama tositerivi kuuluu toiselle pankkitapahtumalle: peru ensin maksava tapahtuma toiminnolla ”Kumoa kirjaus”.",
                "Verifikationsraden som den här transaktionen betalar hör till en annan banktransaktion: ta först tillbaka den betalande transaktionen med ”Ångra bokföringen”.",
                "La línea del asiento que paga este movimiento pertenece a otro movimiento bancario: use primero «Deshacer el registro contable» en el movimiento que paga.",
            ]
        } else {
            [
                "The journal item this transaction pays belongs to another bank transaction: remove it from the paying transaction first.",
                "Die Buchungszeile, die diese Transaktion bezahlt, gehört zu einer anderen Banktransaktion: Entfernen Sie sie zuerst bei der zahlenden Transaktion.",
                "La ligne d’écriture réglée par cette transaction appartient à une autre transaction bancaire : retirez-la d’abord de la transaction qui paie.",
                "Wiersz zapisu opłacany przez tę transakcję należy do innej transakcji bankowej: najpierw usuń go z płacącej transakcji.",
                "Tämän tapahtuman maksama tositerivi kuuluu toiselle pankkitapahtumalle: poista se ensin maksavalta tapahtumalta.",
                "Verifikationsraden som den här transaktionen betalar hör till en annan banktransaktion: ta först bort den från den betalande transaktionen.",
                "La línea del asiento que paga este movimiento pertenece a otro movimiento bancario: quítela primero del movimiento que paga.",
            ]
        },
        &[],
    )
}

/// Whether `line`, of the entry the transaction `booked` was booked as, is its bank side: a line
/// with that transaction's own signed amount, so the other side of a transfer stays free for the
/// other bank's transaction. Where the entry has such a line on the default account of the
/// transaction's journal, only those are, as a split entry may take the same amount from another
/// account. With none there (booked with another bank account, or a journal without a default
/// one) every line of that amount is.
fn bank_side(env: Env<'_>, booked: &Fields, line: &Fields) -> Result<bool, String> {
    let side = |l: &Fields| int(l, "debit").saturating_sub(int(l, "credit"));
    let wanted = int(booked, "amount");
    if side(line) != wanted {
        return Ok(false);
    }
    let own = row(env, "accounting_journal", &text(booked, "journal_id"))?
        .map(|j| text(&j, "default_account_id"))
        .unwrap_or_default();
    if own.is_empty() || text(line, "account_id") == own {
        return Ok(true);
    }
    let entry = J::from(text(line, "move_id"));
    Ok(!env
        .store
        .backend()
        .find("accounting_move_line", "move_id", &entry)
        .map_err(|e| format!("cannot read accounting_move_line: {e}"))?
        .iter()
        .any(|(_, l)| text(l, "account_id") == own && side(l) == wanted))
}

/// Why `item` is not for the transaction `id`, to match it or to pay it: another one is matched
/// to it or booked it as its bank side ([`bank_side`]).
fn held_by_another(env: Env<'_>, item: &str, id: &str) -> Result<Option<String>, String> {
    let b = env.store.backend();
    let matched = b
        .find(LINE_MODEL, "move_line_id", &J::from(item))
        .map_err(|e| format!("cannot read {LINE_MODEL}: {e}"))?
        .iter()
        .any(|(other, f)| other != id && text(f, "state") != "unmatched");
    if matched {
        return Ok(Some(already_matched()));
    }
    let Some(line) = row(env, "accounting_move_line", item)? else {
        return Ok(None);
    };
    let entry = text(&line, "move_id");
    for (_, link) in b
        .find(MODEL, "move_id", &J::from(entry.as_str()))
        .map_err(|e| format!("cannot read {MODEL}: {e}"))?
    {
        let other = text(&link, "bank_line_id");
        if other != id
            && let Some(booked) = row(env, LINE_MODEL, &other)?
            && bank_side(env, &booked, &line)?
            && entry_stands(&*b, &entry)?
        {
            // Undoing that booking would not free the line: it cancels the entry.
            return Ok(Some(say(
                [
                    "This journal item is the bank line of another transaction's booking, so only that transaction can use it.",
                    "Diese Buchungszeile ist die Bankzeile der Buchung einer anderen Transaktion, daher kann nur jene Transaktion sie verwenden.",
                    "Cette ligne d’écriture est la ligne bancaire de la comptabilisation d’une autre transaction : seule cette transaction-là peut l’utiliser.",
                    "Ten wiersz zapisu jest wierszem bankowym księgowania innej transakcji, więc może go użyć tylko tamta transakcja.",
                    "Tämä tositerivi on toisen tapahtuman kirjauksen pankkirivi, joten vain se tapahtuma voi käyttää sitä.",
                    "Verifikationsraden är bankraden i en annan transaktions bokföring, så bara den transaktionen kan använda den.",
                    "Esta línea del asiento es la línea bancaria del registro contable de otro movimiento, así que solo ese movimiento puede usarla.",
                ],
                &[],
            )));
        }
    }
    Ok(None)
}

/// Refuse an item that another transaction holds, in the words of how it holds it.
fn free_for(env: Env<'_>, item: &str, id: &str) -> Result<(), String> {
    held_by_another(env, item, id)?.map_or(Ok(()), Err)
}

/// An edit that names a new item for the transaction to pay: one that no other transaction holds.
/// That another one pays it already is refused by the field itself, which is unique.
fn may_settle(env: Env<'_>, input: &Value) -> Result<(), String> {
    let (Some(id), Some(item)) = (argument(input, "id"), argument(input, "settles_line_id")) else {
        return Ok(());
    };
    match row(env, LINE_MODEL, &id)? {
        Some(bank) if text(&bank, "settles_line_id") != item => free_for(env, &item, &id),
        _ => Ok(()),
    }
}

fn take_back_first() -> String {
    say(
        [
            "This transaction is booked: use Undo booking to take it back.",
            "Diese Transaktion ist gebucht: Nehmen Sie sie mit „Buchung rückgängig machen“ zurück.",
            "Cette transaction est comptabilisée : retirez-la avec « Annuler la comptabilisation ».",
            "Ta transakcja jest zaksięgowana: wycofaj ją przez „Cofnij księgowanie”.",
            "Tämä tapahtuma on kirjattu: peru se toiminnolla ”Kumoa kirjaus”.",
            "Transaktionen är bokförd: ta tillbaka den med ”Ångra bokföringen”.",
            "Este movimiento está contabilizado: retírelo con «Deshacer el registro contable».",
        ],
        &[],
    )
}

/// What an edit of a transaction may not change: what was booked, and what was matched.
fn may_change(env: Env<'_>, input: &Value) -> Result<(), String> {
    let (Some(id), Value::Map(given)) = (argument(input, "id"), input) else {
        return Ok(());
    };
    let Some(bank) = row(env, LINE_MODEL, &id)? else {
        return Ok(());
    };
    let changes = |k: &&str| {
        given
            .get(*k)
            .is_some_and(|v| v.to_json() != bank.get(*k).cloned().unwrap_or(J::Null))
    };
    if ["amount", "date", "journal_id", "settles_line_id"]
        .iter()
        .any(changes)
        && booking(env, &id)?.is_some()
    {
        return Err(take_back_first());
    }
    if text(&bank, "state") == "matched"
        && ["amount", "journal_id", "move_line_id"].iter().any(changes)
    {
        return Err(say(
            [
                "This transaction is matched: undo the match before changing its amount, journal or journal item.",
                "Diese Transaktion ist zugeordnet: Heben Sie die Zuordnung auf, bevor Sie Betrag, Journal oder Buchungszeile ändern.",
                "Cette transaction est rapprochée : annulez le rapprochement avant de changer son montant, son journal ou sa ligne.",
                "Ta transakcja jest dopasowana: cofnij dopasowanie przed zmianą kwoty, dziennika lub wiersza zapisu.",
                "Tämä tapahtuma on kohdistettu: kumoa kohdistus ennen kuin muutat summaa, päiväkirjaa tai tositeriviä.",
                "Transaktionen är matchad: ångra matchningen innan du ändrar belopp, journal eller verifikationsrad.",
                "Este movimiento está emparejado: deshaga el emparejamiento antes de cambiar su importe, diario o línea.",
            ],
            &[],
        ));
    }
    Ok(())
}

/// An entry that a bank transaction names is not taken out of the books under it: not cancelled
/// while matched or reconciled, not reversed while reconciled (`to` is the state it goes to).
pub(crate) fn named_by_the_bank(env: Env<'_>, entry: &str, to: &str) -> Result<(), String> {
    let b = env.store.backend();
    let lines = b
        .find("accounting_move_line", "move_id", &J::from(entry))
        .map_err(|e| format!("cannot read accounting_move_line: {e}"))?;
    for (line, _) in lines {
        let named = b
            .find(LINE_MODEL, "move_line_id", &J::from(line))
            .map_err(|e| format!("cannot read {LINE_MODEL}: {e}"))?;
        let held = named.iter().any(|(_, f)| match text(f, "state").as_str() {
            "reconciled" => true,
            "matched" => to == "cancelled",
            _ => false,
        });
        if held && to == "cancelled" {
            return Err(entry_matched());
        }
        if held {
            return Err(say(
                [
                    "A reconciled bank transaction names a line of this entry: undo the reconciliation first.",
                    "Eine abgeglichene Banktransaktion nennt eine Zeile dieser Buchung: Heben Sie zuerst den Abgleich auf.",
                    "Une transaction bancaire pointée cite une ligne de cette écriture : annulez d’abord le pointage.",
                    "Uzgodniona transakcja bankowa wskazuje wiersz tego zapisu: najpierw cofnij uzgodnienie.",
                    "Täsmäytetty pankkitapahtuma nimeää tämän tositteen rivin: kumoa ensin täsmäytys.",
                    "En avstämd banktransaktion nämner en rad i verifikationen: ångra först avstämningen.",
                    "Un movimiento bancario conciliado nombra una línea de este asiento: deshaga primero la conciliación.",
                ],
                &[],
            ));
        }
    }
    Ok(())
}

/// The `dry_run` of a call, read as [`crate::sie::yes_no`] reads it.
fn dry_run(input: &Value) -> Result<bool, String> {
    let given = match input {
        Value::Map(m) => m.get("dry_run"),
        _ => None,
    };
    crate::sie::yes_no(given, "dry_run")
}

/// Keep the transaction, its booking and its match saying the same.
fn tie(d: &Arc<Dispatcher>, store: &Store) {
    for (command, reconcile) in [
        ("accounting_bank_statement_line.match", false),
        ("accounting_bank_statement_line.reconcile", true),
    ] {
        let (st, dw) = (store.clone(), Arc::downgrade(d));
        d.around(
            command,
            Box::new(move |_, input, run| {
                let d = dw.upgrade().ok_or("the dispatcher is gone")?;
                d.serialized(|| {
                    fits(Env { d: &d, store: &st }, input, reconcile)?;
                    run(input)
                })?
            }),
        );
    }
    let (st, dw) = (store.clone(), Arc::downgrade(d));
    d.around(
        "accounting_bank_statement_line.unmatch",
        Box::new(move |_, input, run| {
            let d = dw.upgrade().ok_or("the dispatcher is gone")?;
            d.serialized(|| {
                if let Some(id) = argument(input, "id")
                    && booking(Env { d: &d, store: &st }, &id)?.is_some()
                {
                    return Err(take_back_first());
                }
                run(input)
            })?
        }),
    );
    // Screens: `accounting_move.cancel` and `.reverse` are wrapped by the credit of an invoice,
    // and the edit of an entry's state is screened with its VAT (`vat::tie`).
    for (command, to) in [
        ("accounting_move.cancel", "cancelled"),
        ("accounting_move.reverse", "reversed"),
    ] {
        let (st, dw) = (store.clone(), Arc::downgrade(d));
        d.screen(
            command,
            Box::new(move |_, input| {
                let d = dw.upgrade().ok_or("the dispatcher is gone")?;
                if let Some(id) = argument(input, "id") {
                    named_by_the_bank(Env { d: &d, store: &st }, &id, to)?;
                }
                Ok(None)
            }),
        );
    }
    let (st, dw) = (store.clone(), Arc::downgrade(d));
    d.screen(
        "accounting_bank_statement_line.update",
        Box::new(move |_, input| {
            let d = dw.upgrade().ok_or("the dispatcher is gone")?;
            may_change(Env { d: &d, store: &st }, input)?;
            Ok(None)
        }),
    );
    // Naming the item to pay is checked and written as one step, so that no match comes between.
    let (st, dw) = (store.clone(), Arc::downgrade(d));
    d.around(
        "accounting_bank_statement_line.update",
        Box::new(move |_, input, run| {
            let d = dw.upgrade().ok_or("the dispatcher is gone")?;
            d.serialized(|| {
                may_settle(Env { d: &d, store: &st }, input)?;
                run(input)
            })?
        }),
    );
    let (st, dw) = (store.clone(), Arc::downgrade(d));
    d.screen(
        "accounting_bank_statement_line.delete",
        Box::new(move |_, input| {
            let d = dw.upgrade().ok_or("the dispatcher is gone")?;
            if let Some(id) = argument(input, "id")
                && booking(Env { d: &d, store: &st }, &id)?.is_some()
            {
                return Err(take_back_first());
            }
            Ok(None)
        }),
    );
}

pub fn register(d: &Arc<Dispatcher>, store: &Store) {
    let m = module();
    tie(d, store);
    let (weak, st): (Weak<Dispatcher>, Store) = (Arc::downgrade(d), store.clone());
    let (weak2, st2) = (weak.clone(), st.clone());
    d.register_with_actor(
        &m,
        MODEL,
        "suggest",
        Box::new(move |input| {
            let a = Actor::from_input(input);
            let groups: Vec<&str> = a.groups.iter().map(String::as_str).collect();
            let p = Principal::user(&a.caller, &groups);
            let d = weak2.upgrade().ok_or("the dispatcher is gone")?;
            let sug = suggest(Env { d: &d, store: &st2 }, &p, &s(input, "bank_line"))?;
            let items = sug
                .iter()
                .map(|x| {
                    let cands = x
                        .matches
                        .iter()
                        .map(|(c, r)| {
                            Value::map([
                                ("invoice_id", Value::text(&c.invoice_id)),
                                ("number", Value::text(&c.number)),
                                ("amount", Value::Int(c.amount)),
                                ("basis", Value::text(c.basis)),
                                ("account_id", Value::text(&c.account_id)),
                                ("reference_match", Value::Bool(*r)),
                            ])
                        })
                        .collect();
                    Value::map([
                        ("bank_line_id", Value::text(&x.bank_line_id)),
                        ("date", Value::text(&x.date)),
                        ("label", Value::text(&x.label)),
                        ("amount", Value::Int(x.amount)),
                        ("candidates", Value::List(cands)),
                    ])
                })
                .collect();
            Ok(Value::map([
                ("ok", Value::Bool(true)),
                ("suggestions", Value::List(items)),
            ]))
        }),
    );
    let st3 = st.clone();
    d.register(
        &m,
        MODEL,
        "get",
        Box::new(move |input| {
            let lid = s(input, "bank_line");
            let lid = if lid.is_empty() { s(input, "id") } else { lid };
            let b = st3.backend();
            let rows = b.list(MODEL).map_err(|e| e.to_string())?;
            let Some((_, f)) = rows.iter().find(|(_, f)| text(f, "bank_line_id") == lid) else {
                return Ok(Value::map([
                    ("id", Value::text(&lid)),
                    ("bank_line_id", Value::text(&lid)),
                    ("booked", Value::Bool(false)),
                ]));
            };
            let mid = text(f, "move_id");
            let state = b
                .get("accounting_move", &mid)
                .map_err(|e| e.to_string())?
                .map(|m| text(&m, "state"))
                .unwrap_or_default();
            let undoable = state != "posted" && !(state == "reversed" && entry_stands(&*b, &mid)?);
            Ok(Value::map([
                ("id", Value::text(&lid)),
                ("bank_line_id", Value::text(&lid)),
                ("booked", Value::Bool(true)),
                ("invoice_id", Value::text(&text(f, "invoice_id"))),
                ("move_id", Value::text(&mid)),
                ("move_state", Value::text(&state)),
                ("undoable", Value::Bool(undoable)),
            ]))
        }),
    );
    let (weak3, st4) = (weak.clone(), st.clone());
    d.register_with_actor(
        &m,
        MODEL,
        "unbook",
        Box::new(move |input| {
            let dry = dry_run(input)?;
            let a = Actor::from_input(input);
            if a.agent && !dry {
                return Err("an agent may only dry-run taking back a bank booking (dry_run=true); ask the person to run it".into());
            }
            let groups: Vec<&str> = a.groups.iter().map(String::as_str).collect();
            let p = Principal::user(&a.caller, &groups);
            let d = weak3.upgrade().ok_or("the dispatcher is gone")?;
            let u = unbook(Env { d: &d, store: &st4 }, &p, &s(input, "bank_line"), dry)?;
            Ok(Value::map([
                ("ok", Value::Bool(true)),
                ("written", Value::Bool(!dry)),
                ("move_id", Value::text(&u.move_id)),
                ("move_cancelled", Value::Bool(u.cancelled)),
                ("unmatched", Value::Bool(u.unmatched)),
                ("freed_item", Value::text(&u.settled_item)),
            ]))
        }),
    );
    d.register_with_actor(
        &m,
        MODEL,
        "book",
        Box::new(move |input| {
            let dry = dry_run(input)?;
            let a = Actor::from_input(input);
            if a.agent && !dry {
                return Err("an agent may only dry-run the bank booking (dry_run=true); ask the person to run it".into());
            }
            let groups: Vec<&str> = a.groups.iter().map(String::as_str).collect();
            let p = Principal::user(&a.caller, &groups);
            let d = weak.upgrade().ok_or("the dispatcher is gone")?;
            let inp = Input {
                bank_line: s(input, "bank_line"),
                invoice: s(input, "invoice"),
                counter_account: s(input, "counter_account"),
                bank_account: s(input, "bank_account"),
                date: s(input, "date"),
            };
            let (pl, mid) = book(Env { d: &d, store: &st }, &p, &inp, dry)?;
            let lines = pl
                .lines
                .iter()
                .map(|l| {
                    Value::map([
                        ("account", Value::text(&l.account)),
                        ("debit", Value::Int(l.debit)),
                        ("credit", Value::Int(l.credit)),
                    ])
                })
                .collect();
            let mut out = vec![
                ("ok", Value::Bool(true)),
                ("written", Value::Bool(!dry)),
                ("amount", Value::Int(pl.amount)),
                ("lines", Value::List(lines)),
                (
                    "notes",
                    Value::List(pl.notes.iter().map(|n| Value::text(n)).collect()),
                ),
            ];
            if let Some(m) = mid {
                out.push(("move_id", Value::text(&m)));
            }
            Ok(Value::Map(
                out.into_iter().map(|(k, v)| (k.to_string(), v)).collect(),
            ))
        }),
    );
}
