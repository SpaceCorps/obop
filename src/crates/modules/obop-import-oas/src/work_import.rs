//! Projects, tracked time, issued invoices and credit notes into obop.
//!
//! - *Projects* become `projects_project` with one `projects_task` per activity that was used,
//!   because a time entry in obop belongs to a task.
//! - *Time* becomes `timesheets_entry` in whole minutes. An entry that an OAS invoice billed gets
//!   the `time_billing` link to that invoice, so obop cannot bill it again.
//! - *Issued invoices* keep their legal number. `invoice.post` would give each one a new number of
//!   obop's own series and book it a second time, so an invoice is created as a draft through the
//!   commands and then closed here, in one batch: posted, its OAS number, the link to its imported
//!   voucher, the credit link and the original as OAS held it ([`ORIGINAL_MODEL`]). Because
//!   `invoice.post` is not run, the batch also sets what it and `invoice_credit.create` would have
//!   kept on the invoice (D122): the customer's name and VAT number as OAS printed them, and
//!   `credit_of`. That is a posting, so it happens only with `--post`; without it the invoices,
//!   and the time they billed, wait and the report says so.

use crate::books::{self, Link, Sale};
use crate::work::{Entry, Invoice, Project, QUANTITY_SCALE, Work};
use crate::{Ctx, Oas, Only, Options, Report, Row, drafts, nonempty, obj};
use obop_commands::ModuleInfo;
use obop_storage::{Fields, Op};
use obop_values::Instant;
use serde_json::{Value as J, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;

/// The invoice as OAS held it, for what `invoice` has no field for (VAT rate and amounts,
/// service date, notes, units, the printed address of the customer). The id is the obop invoice's.
pub const ORIGINAL_MODEL: &str = "oas_invoice_original";

/// The longest day `timesheets_entry.minutes` takes.
const MAX_MINUTES: i64 = 1440;

pub(crate) struct Have {
    pub(crate) invoicing: bool,
    time: bool,
    /// `projects_project` has a `description`.
    description: bool,
    /// A journal item can name the item it takes back (D123).
    offsets: bool,
}

impl Have {
    pub fn of(models: &HashSet<String>, meta: &[ModuleInfo]) -> Self {
        let all = |ms: &[&str]| ms.iter().all(|m| models.contains(*m));
        let has = |model: &str, field: &str| {
            meta.iter()
                .flat_map(|m| &m.models)
                .filter(|m| m.name == model)
                .any(|m| m.fields.iter().any(|f| f.name == field))
        };
        Self {
            invoicing: all(&["invoice", "invoice_line"]),
            time: all(&["projects_project", "projects_task", "timesheets_entry"]),
            description: has("projects_project", "description"),
            offsets: has("accounting_move_line", "credited_by_line_id"),
        }
    }
}

/// A time entry with what obop stores of it worked out.
struct Timed<'a> {
    e: &'a Entry,
    minutes: i64,
    day: String,
    text: String,
}

/// What the file holds, sorted into what can be imported and what cannot.
pub(crate) struct Plan<'a> {
    projects: Vec<&'a Project>,
    /// `(project id, activity)` of every entry that is imported.
    tasks: BTreeSet<(i64, String)>,
    time: Vec<Timed<'a>>,
    /// Entries of invoices that are not imported (yet): held back, or they could be billed twice.
    waiting: usize,
    /// The issued invoices of the file.
    pub(crate) invoices: Vec<&'a Invoice>,
    /// The voucher of each invoice (invoice id, voucher id).
    pub(crate) vouchers: HashMap<i64, i64>,
    /// `--only` takes no projects and no time, so the report of the check says nothing of it.
    time_left_out: bool,
    offsets: bool,
}

/// Rounded to whole minutes, half up.
fn minutes(secs: i64) -> i64 {
    (secs + 30) / 60
}

fn clock(at: Instant, offset: i32) -> String {
    let s = (at.micros().div_euclid(1_000_000) + i64::from(offset)).rem_euclid(86_400);
    format!("{:02}:{:02}", s / 3600, s / 60 % 60)
}

fn time_of<'a>(cx: &Ctx<'_>, e: &'a Entry) -> Result<Timed<'a>, String> {
    let zone = cx
        .app
        .dispatcher
        .zones()
        .zone(Some(&e.tz))
        .map_err(|x| x.to_string())?;
    let at = |s: &str| Instant::parse(s).map_err(|x| format!("{s:?}: {x}"));
    let (start, end) = (at(&e.start_utc)?, at(&e.end_utc)?);
    let secs = (end.micros() - start.micros()).div_euclid(1_000_000);
    if secs < 0 {
        return Err("it ends before it starts".into());
    }
    let m = minutes(secs);
    if m > MAX_MINUTES {
        return Err(format!(
            "it is {m} minutes long, more than the {MAX_MINUTES} of a day that a time entry takes"
        ));
    }
    let mut text = e.message.trim().to_string();
    if !text.is_empty() {
        text.push(' ');
    }
    let _ = write!(
        text,
        "({}-{} {}, OAS entry {}",
        clock(start, zone.offset_secs(start)),
        clock(end, zone.offset_secs(end)),
        e.tz,
        e.id
    );
    if !e.created_by.is_empty() {
        let _ = write!(text, ", logged by {}", e.created_by);
    }
    text.push(')');
    Ok(Timed {
        e,
        minutes: m,
        day: zone.date_text(start),
        text,
    })
}

/// A sale that obop booked by an entry of its own, apart from the OAS voucher or draft of it.
pub(crate) struct Elsewhere {
    invoice: String,
    /// How the report names the entry.
    entry: String,
    state: String,
}

impl Elsewhere {
    pub fn describe(&self) -> String {
        let state = match self.state.as_str() {
            "reversed" => "reversed, but its opposite entry is not posted",
            other => other,
        };
        format!(
            "the sale of invoice {} is already booked in obop by the entry {} ({state})",
            self.invoice, self.entry
        )
    }
}

/// Whether the entry still stands in the books, as booking and crediting read it (D122): a draft
/// or posted one, or a reversed one whose opposite entry is not posted yet. A cancelled or deleted
/// one, and a reversed one that is offset, books nothing.
pub(crate) fn stands(cx: &Ctx<'_>, entry: &str) -> bool {
    let text = |field: &str| cx.text("accounting_move", entry, field);
    match text("state").as_str() {
        "" | "cancelled" => false,
        "reversed" => {
            // The opposite entry names the reversed one by its number, in the same journal.
            let (number, journal) = (text("number"), text("journal_id"));
            let opposite = cx
                .app
                .store
                .backend()
                .find("accounting_move", "reference", &J::from(number.as_str()))
                .unwrap_or_default();
            number.is_empty()
                || !opposite.iter().any(|(_, o)| {
                    let is = |k: &str, v: &str| o.get(k).and_then(J::as_str) == Some(v);
                    is("state", "posted") && is("journal_id", &journal)
                })
        }
        _ => true,
    }
}

/// The credit notes that were made in obop, not imported from the file, of the invoice record
/// `original` and still take it back: (their id, their entry).
fn own_credits(cx: &Ctx<'_>, original: &str) -> Vec<(String, String)> {
    let imported: HashSet<&str> = cx
        .ledger
        .iter()
        .filter(|((table, _), _)| table == "invoice")
        .map(|(_, (id, _))| id.as_str())
        .collect();
    cx.app
        .store
        .backend()
        .find("invoice_credit", "original_id", &J::from(original))
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(_, f)| {
            let text = |k: &str| f.get(k).and_then(J::as_str).unwrap_or_default();
            let note = text("credit_invoice_id");
            if imported.contains(note) {
                return None;
            }
            let state = cx.text("invoice", note, "state");
            (!matches!(state.as_str(), "" | "cancelled") || stands(cx, text("move_id")))
                .then(|| (note.to_string(), text("move_id").to_string()))
        })
        .collect()
}

/// The invoices with a ledger draft or a voucher whose link is a live entry that is neither, so
/// that carrying or importing the OAS one books the sale a second time: invoice id -> that entry.
pub(crate) fn booked_elsewhere(cx: &Ctx<'_>, oas: &Oas, work: &Work) -> BTreeMap<i64, Elsewhere> {
    let customers: HashMap<i64, &str> = oas
        .customers
        .iter()
        .map(|c| (c.id, c.name.as_str()))
        .collect();
    let backend = cx.app.store.backend();
    work.invoices
        .iter()
        .filter(|i| i.issued)
        .filter_map(|i| {
            let (record, _) = cx.done("invoice", &i.id.to_string())?;
            let link = backend.get("invoice_posting", record).ok().flatten()?;
            let entry = link.get("move_id")?.as_str()?;
            if !stands(cx, entry) {
                return None;
            }
            let state = cx.text("accounting_move", entry, "state");
            let name = customers.get(&i.customer).copied().unwrap_or_default();
            let voucher = books::sale(cx, oas, i, name).one();
            if voucher.is_none() && i.ledger_draft.is_none() {
                return None;
            }
            let of_file = |table: &str, id: Option<i64>| {
                id.and_then(|id| cx.done(table, &id.to_string()))
                    .is_some_and(|x| x.0 == entry)
            };
            if of_file("voucher", voucher) || of_file(drafts::TABLE, i.ledger_draft) {
                return None;
            }
            let shown = [
                cx.text("accounting_move", entry, "number"),
                cx.text("accounting_move", entry, "reference"),
            ]
            .into_iter()
            .find(|s| !s.is_empty())
            .unwrap_or_else(|| entry.to_string());
            Some((
                i.id,
                Elsewhere {
                    invoice: i.label(),
                    entry: shown,
                    state,
                },
            ))
        })
        .collect()
}

/// The credit-note drafts whose original invoice nothing booked, not as a voucher and not as a
/// pending draft: draft id -> the original's number.
pub(crate) fn unbooked_credits(cx: &Ctx<'_>, oas: &Oas, work: &Work) -> BTreeMap<i64, String> {
    let pending: HashSet<i64> = oas.drafts.iter().map(|d| d.id).collect();
    let customers: HashMap<i64, &str> = oas
        .customers
        .iter()
        .map(|c| (c.id, c.name.as_str()))
        .collect();
    work.invoices
        .iter()
        .filter(|i| i.issued)
        .filter_map(|i| {
            let draft = i.ledger_draft.filter(|d| pending.contains(d))?;
            let original = work.invoices.iter().find(|o| Some(o.id) == i.credits)?;
            let name = customers
                .get(&original.customer)
                .copied()
                .unwrap_or_default();
            let booked = books::sale(cx, oas, original, name) != Sale::None
                || original.ledger_draft.is_some_and(|d| pending.contains(&d));
            (!booked).then(|| (draft, original.label()))
        })
        .collect()
}

/// Sort the rows of the file. Problems stop the run before anything is written; notes do not.
pub(crate) fn plan<'a>(
    cx: &Ctx<'_>,
    oas: &'a Oas,
    work: &'a Work,
    have: &Have,
    opts: &Options,
    problems: &mut Vec<String>,
    notes: &mut Vec<String>,
) -> Plan<'a> {
    let mut out = Plan {
        projects: vec![],
        tasks: BTreeSet::new(),
        time: vec![],
        waiting: 0,
        invoices: vec![],
        vouchers: HashMap::new(),
        time_left_out: opts.only.is_some(),
        offsets: have.offsets,
    };
    if have.invoicing && opts.only.is_none_or(Only::invoices) {
        plan_invoices(cx, oas, work, opts, &mut out, problems, notes);
    }
    if have.time && opts.only.is_none() {
        plan_time(cx, work, have, opts, &mut out, problems, notes);
    }
    out
}

fn plan_invoices<'a>(
    cx: &Ctx<'_>,
    oas: &'a Oas,
    work: &'a Work,
    opts: &Options,
    out: &mut Plan<'a>,
    problems: &mut Vec<String>,
    notes: &mut Vec<String>,
) {
    let customers: HashMap<i64, &str> = oas
        .customers
        .iter()
        .map(|c| (c.id, c.name.as_str()))
        .collect();
    let numbers = crate::existing(cx.app, "invoice", "number");
    let drafts = work.invoices.iter().filter(|i| !i.issued).count();
    if drafts > 0 {
        notes.push(format!(
            "{drafts} draft invoice(s) are not imported: issue or delete them in OAS and run again, or write them in obop"
        ));
    }
    // Invoices with no entry at all, apart from the credit notes and the credited ones.
    let (mut unbooked, mut credit_unbooked, mut credited_unbooked) = (vec![], vec![], vec![]);
    // Invoices whose booking is only a draft that is (or becomes) a draft entry, or that wait for
    // OAS to approve a draft that obop has no live entry of.
    let (mut on_draft, mut unlinked, mut awaiting) = (vec![], vec![], vec![]);
    // Invoices that more than one voucher of the file could be the sale of.
    let mut ambiguous = vec![];
    let backend = cx.app.store.backend();
    let issued: HashSet<i64> = work
        .invoices
        .iter()
        .filter(|i| i.issued)
        .map(|i| i.id)
        .collect();
    let elsewhere = booked_elsewhere(cx, oas, work);
    for i in work.invoices.iter().filter(|i| i.issued) {
        let label = i.label();
        let mut bad = |m: String| problems.push(format!("invoice {label}: {m}"));
        if i.number.is_none() {
            bad("it is issued but has no number".into());
        }
        if i.lines.is_empty() {
            bad("it has no lines".into());
        }
        if let Err(e) = i.net().and_then(|_| i.vat()) {
            bad(e);
        }
        if let Some(o) = i.credits
            && !issued.contains(&o)
        {
            bad(format!(
                "it credits invoice id {o}, which is not an issued invoice"
            ));
        }
        let Some(name) = customers.get(&i.customer) else {
            bad(format!("customer id {} is not in the file", i.customer));
            continue;
        };
        match cx.done("invoice", &i.id.to_string()) {
            Some((_, h)) if *h != i.hash() => {
                bad("it was imported, but the file now says something else: the OAS history changed".into());
            }
            Some((id, _)) => {
                if cx.text("invoice", id, "state") == "cancelled" {
                    bad(
                        "its record was cancelled in obop before the import had finished it".into(),
                    );
                }
            }
            None if numbers.contains_key(&label) => bad(
                "obop already has an invoice with this number that did not come from this file"
                    .into(),
            ),
            None => {}
        }
        // One invoice gets one credit: the file's must not come on top of one made in obop.
        let finished = cx
            .done("invoice", &i.id.to_string())
            .is_some_and(|(id, _)| cx.text("invoice", id, "state") == "posted");
        if !finished
            && let Some((original, _)) = i.credits.and_then(|o| cx.done("invoice", &o.to_string()))
        {
            let of = cx.text("invoice", original, "number");
            for (note, entry) in own_credits(cx, original) {
                if cx.text("invoice", &note, "state") == "posted" {
                    // Nothing is taken back twice once its entry was taken out of the books.
                    if stands(cx, &entry) {
                        let own = cx.text("invoice", &note, "number");
                        notes.push(format!(
                            "WARNING: invoice {label}: obop has posted a credit note of its own ({own}) for {of}, so the sale is taken back twice: reverse the entry of {own} and post the opposite entry (post the entry itself first if it is still a draft)"
                        ));
                    }
                    continue;
                }
                let m = format!(
                    "obop has credited {of} itself (a credit note that is not posted), and one invoice gets one credit: cancel that credit note (or its entry, if the note is cancelled already) and run again"
                );
                if opts.post {
                    bad(m);
                } else {
                    notes.push(format!("WARNING: invoice {label}: {m}"));
                }
            }
        }
        let pending = i
            .ledger_draft
            .is_some_and(|d| oas.drafts.iter().any(|x| x.id == d));
        // Whether the draft's carried entry still stands as a draft or posted one.
        let carried = i
            .ledger_draft
            .and_then(|d| cx.done(drafts::TABLE, &d.to_string()))
            .map(|(entry, _)| {
                matches!(
                    cx.text("accounting_move", entry, "state").as_str(),
                    "draft" | "posted"
                )
            });
        // The draft is a live entry, or becomes one in this run.
        let draft = carried.unwrap_or(opts.drafts && pending);
        if !opts.post
            && draft
            && let Some((id, _)) = cx.done("invoice", &i.id.to_string())
            && backend.get("invoice_posting", id).ok().flatten().is_none()
        {
            unlinked.push(label.clone());
        }
        match books::sale(cx, oas, i, name) {
            Sale::One(v) => {
                out.vouchers.insert(i.id, v);
                if let Some(sale) = elsewhere.get(&i.id) {
                    // With `--only` the voucher is written only when the books hold it already.
                    let held = opts.only.is_none() || cx.done("voucher", &v.to_string()).is_some();
                    let advice = match oas.vouchers.iter().find(|x| x.id == v) {
                        Some(voucher) if !held => format!(
                            "OAS booked it by voucher {}, which obop does not hold: do not import that voucher on top of this entry, and if the books hold it already with another date or other lines, keep only one of the two",
                            voucher.reference()
                        ),
                        // A run with `--post` first moves what the import booked against the entry.
                        _ => format!(
                            "its OAS voucher books it too: {}take back the entry made in obop (cancel it, or reverse it and post the opposite entry){}, then run this import again with --post, which moves the invoice to the voucher's entry; do not book it in between. If a posted credit note made in obop takes it back, keep that entry and reverse the voucher's entry instead",
                            if opts.post && !opts.dry_run {
                                ""
                            } else {
                                "run this import with --post first, then "
                            },
                            drafts::FIRST
                        ),
                    };
                    notes.push(format!("WARNING: {}, and {advice}", sale.describe()));
                }
            }
            Sale::Several => ambiguous.push(label),
            // Booked in obop already; a pending draft of it is warned about with the drafts.
            Sale::None if elsewhere.contains_key(&i.id) => {}
            Sale::None if draft => on_draft.push(label),
            Sale::None if pending => awaiting.push(label),
            Sale::None if i.credits.is_some() => credit_unbooked.push(label),
            Sale::None => match work
                .invoices
                .iter()
                .find(|c| c.issued && c.credits == Some(i.id))
            {
                Some(credit) => {
                    credited_unbooked.push(format!("{label} (credited by {})", credit.label()));
                }
                None => unbooked.push(label),
            },
        }
        out.invoices.push(i);
    }
    if !unbooked.is_empty() {
        let check = if opts.only.is_some() {
            ". Before booking one in obop, check that the books do not hold its sale already"
        } else {
            ""
        };
        notes.push(format!(
            "{} issued invoice(s) have no voucher in the file (the OAS ledger draft was not approved, or its text was changed), so they are imported without a journal entry: {}{check}. Book to ledger uses the company's VAT code, not the rate on the invoice",
            unbooked.len(),
            unbooked.join(", ")
        ));
    }
    if !ambiguous.is_empty() {
        notes.push(format!(
            "for {} invoice(s) the voucher of the sale cannot be told (more than one fits, or their drafts have the same content), so obop links them to no voucher: do not book them in obop, and where one is linked to its draft entry, check in OAS which voucher is its sale before you post or cancel that entry: {}",
            ambiguous.len(),
            ambiguous.join(", ")
        ));
    }
    if !awaiting.is_empty() {
        notes.push(format!(
            "{} issued invoice(s) wait for OAS to approve their ledger draft, and obop has no live entry of that draft ({} carries the drafts, and a cancelled one is not carried again): do not book them in obop, and enter no reversal for a credit note among them: {}",
            awaiting.len(),
            if opts.only.is_some() {
                "--only invoices,drafts"
            } else {
                "--drafts"
            },
            awaiting.join(", ")
        ));
    }
    if !credited_unbooked.is_empty() {
        notes.push(format!(
            "{} credited invoice(s) are imported without a journal entry: do not book them, a booking would count a sale that was taken back; where the books hold the reversal of one but not its sale, enter that sale as an entry of your own: {}",
            credited_unbooked.len(),
            credited_unbooked.join(", ")
        ));
    }
    if !credit_unbooked.is_empty() {
        notes.push(format!(
            "{} credit note(s) are imported without a journal entry, and obop books none on its own: if the books hold the sale but not its reversal, enter the reversal as an entry of your own: {}",
            credit_unbooked.len(),
            credit_unbooked.join(", ")
        ));
    }
    if !on_draft.is_empty() {
        notes.push(format!(
            "{} issued invoice(s) have only an unapproved ledger draft: with --post they are linked to its draft entry, which is not books until approved: {}",
            on_draft.len(),
            on_draft.join(", ")
        ));
    }
    if !unlinked.is_empty() {
        notes.push(format!(
            "imported invoice(s) not linked to their carried draft entry yet (run with --post to link them, and do not book them in obop): {}",
            unlinked.join(", ")
        ));
    }
    if !out.invoices.is_empty() {
        notes.push(format!(
            "invoices keep their OAS number and the customer's name and VAT number as printed; the VAT rate and amounts, service date, notes, units and the printed address have no field on an obop invoice and are kept in {ORIGINAL_MODEL}. Keep the OAS file or the printed invoices: they are the originals"
        ));
        notes.push(
            "OAS does not record which invoice a payment was for, so a paid invoice and its receivable item still list as open (Open items) and bank matching offers it: do not book again a payment that an imported voucher books. Imported items have no due date, so no overdue list shows them".into(),
        );
        if opts.post && !cx.p.allows("invoicing.manager") {
            problems.push(
                "--post also closes the imported invoices, which needs the invoicing.manager group"
                    .into(),
            );
        }
    }
}

/// What a fixed price is called in the description of a project.
fn fixed_price(p: &Project) -> Option<String> {
    let price = p.price?;
    Some(format!(
        "Fixed price: {}.{:02} {}",
        price / 100,
        price % 100,
        p.currency
    ))
}

/// Fixed prices go into the description of the projects this import creates; the ones that
/// cannot are listed.
fn fixed_notes(cx: &Ctx<'_>, work: &Work, have: &Have, notes: &mut Vec<String>) {
    let fixed: Vec<&Project> = work.projects.iter().filter(|p| p.fixed).collect();
    if fixed.is_empty() {
        return;
    }
    let goes = if have.description {
        "it is written in the description of each project this import creates, and "
    } else {
        ""
    };
    notes.push(format!(
        "{} project(s) have a fixed price, which obop has no field for: {goes}their time is not billable",
        fixed.len()
    ));
    let names = crate::existing(cx.app, "projects_project", "name");
    for p in fixed {
        let Some(line) = fixed_price(p) else { continue };
        let record = cx
            .done("project", &p.id.to_string())
            .map(|x| x.0.clone())
            .or_else(|| names.get(&p.name).cloned());
        let why = match record {
            Some(id)
                if cx
                    .text("projects_project", &id, "description")
                    .contains(&line) =>
            {
                continue;
            }
            Some(_) => "the project is in obop already and is not changed",
            None if have.description => continue,
            None => "projects here have no description",
        };
        notes.push(format!(
            "not carried: project {}, {line} ({why}); write it down in obop yourself",
            p.name
        ));
    }
}

fn plan_time<'a>(
    cx: &Ctx<'_>,
    work: &'a Work,
    have: &Have,
    opts: &Options,
    out: &mut Plan<'a>,
    problems: &mut Vec<String>,
    notes: &mut Vec<String>,
) {
    let known: HashSet<i64> = work.projects.iter().map(|p| p.id).collect();
    // An invoice that is finished in obop, or that this run finishes.
    let closed: HashSet<i64> = out
        .invoices
        .iter()
        .filter(|i| {
            opts.post
                || cx
                    .done("invoice", &i.id.to_string())
                    .is_some_and(|(id, _)| cx.text("invoice", id, "state") == "posted")
        })
        .map(|i| i.id)
        .collect();
    let (mut deleted, mut running, mut rounded, mut late) = (0, 0, 0, vec![]);
    let mut changed = vec![];
    let mut authors: BTreeSet<&str> = BTreeSet::new();
    for e in &work.entries {
        let done = cx.done("time_entry", &e.id.to_string());
        if e.deleted {
            deleted += 1;
            if done.is_some() {
                late.push(e.id.to_string());
            }
            continue;
        }
        if e.end_utc.is_empty() {
            running += 1;
            continue;
        }
        if !known.contains(&e.project) {
            problems.push(format!(
                "time entry {}: project id {} is not in the file",
                e.id, e.project
            ));
            continue;
        }
        if done.is_none() && e.invoice.is_some_and(|i| !closed.contains(&i)) {
            out.waiting += 1;
            continue;
        }
        if done.is_some_and(|(_, h)| *h != e.hash()) {
            changed.push(e.id.to_string());
        }
        match time_of(cx, e) {
            Err(m) => problems.push(format!("time entry {}: {m}", e.id)),
            Ok(t) => {
                if !e.start_utc.ends_with(":00Z") || !e.end_utc.ends_with(":00Z") {
                    rounded += 1;
                }
                authors.insert(&e.created_by);
                out.tasks.insert((e.project, e.activity.clone()));
                out.time.push(t);
            }
        }
    }
    out.projects = work.projects.iter().collect();
    let mut note = |n: usize, m: &str| {
        if n > 0 {
            notes.push(format!(
                "{n} time entr{} {m}",
                if n == 1 { "y" } else { "ies" }
            ));
        }
    };
    note(deleted, "deleted in OAS: not imported");
    note(
        running,
        "with a running timer: not imported, stop the timer and run again",
    );
    note(rounded, "logged with seconds: rounded to whole minutes");
    note(
        out.waiting,
        "on an invoice that is not imported yet: held back, so that they cannot be billed twice (--post imports the issued invoices)",
    );
    if !changed.is_empty() {
        notes.push(format!(
            "time entries changed in OAS after they were imported; the obop entries keep the old values: OAS ids {}",
            changed.join(", ")
        ));
    }
    if !late.is_empty() {
        notes.push(format!(
            "time entries deleted in OAS after they were imported; the obop entries are still there: OAS ids {}",
            late.join(", ")
        ));
    }
    if !out.time.is_empty() {
        notes.push(format!(
            "time: every entry gets you ({}) as its worker; start, end, zone and who logged it are in the description{}",
            cx.p.id,
            if authors.len() > 1 {
                format!(" ({} different people logged time in OAS)", authors.len())
            } else {
                String::new()
            }
        ));
        notes.push(
            "time that is not invoiced arrives as drafts: submit and approve it in obop before it can be billed".into(),
        );
    }
    fixed_notes(cx, work, have, notes);
    if opts.post
        && !cx.p.allows("timesheets.manager")
        && out.time.iter().any(|t| t.e.invoice.is_some())
    {
        problems.push(
            "--post also approves the time that OAS invoiced, which needs the timesheets.manager group".into(),
        );
    }
}

fn row(from: &str, to: &str) -> Row {
    Row {
        from: from.into(),
        to: to.into(),
        ..Row::default()
    }
}

fn task_key(project: i64, activity: &str) -> String {
    format!("{project}/{activity}")
}

/// The report rows of a dry run or a refused run.
pub(crate) fn dry_rows(
    cx: &Ctx<'_>,
    work: &Work,
    pl: &Plan<'_>,
    have: &Have,
    opts: &Options,
    rep: &mut Report,
) {
    let count = |r: &mut Row, table: &str, keys: &mut dyn Iterator<Item = String>| {
        for k in keys {
            if cx.done(table, &k).is_some() {
                r.already += 1;
            } else {
                r.new += 1;
            }
        }
    };
    if opts.only.is_none() && (!work.projects.is_empty() || !work.entries.is_empty()) {
        let mut p = row("project", "projects_project");
        let mut t = row("activity", "projects_task");
        let mut e = row("time_entry", "timesheets_entry");
        if have.time {
            let names = crate::existing(cx.app, "projects_project", "name");
            for x in &pl.projects {
                if cx.done("project", &x.id.to_string()).is_some() {
                    p.already += 1;
                } else if names.contains_key(&x.name) {
                    p.matched += 1;
                } else {
                    p.new += 1;
                }
            }
            count(
                &mut t,
                "activity",
                &mut pl.tasks.iter().map(|(p, a)| task_key(*p, a)),
            );
            count(
                &mut e,
                "time_entry",
                &mut pl.time.iter().map(|t| t.e.id.to_string()),
            );
            e.note = format!(
                "{} minute(s)",
                pl.time.iter().map(|t| t.minutes).sum::<i64>()
            );
        } else {
            p.note = "projects and timesheets not installed: skipped".into();
        }
        rep.rows.extend([p, t, e]);
    }
    if !work.invoices.is_empty() && opts.only.is_none_or(Only::invoices) {
        let mut r = row("invoice+line", "invoice(+_line)");
        if !have.invoicing {
            r.note = "invoicing not installed: skipped".into();
        } else if opts.post {
            count(
                &mut r,
                "invoice",
                &mut pl.invoices.iter().map(|i| i.id.to_string()),
            );
        } else {
            waiting_note(cx, pl, &mut r);
        }
        rep.rows.push(r);
    }
}

fn waiting_note(cx: &Ctx<'_>, pl: &Plan<'_>, r: &mut Row) {
    r.already = pl
        .invoices
        .iter()
        .filter(|i| cx.done("invoice", &i.id.to_string()).is_some())
        .count();
    let n = pl.invoices.len() - r.already;
    if n > 0 {
        r.note = format!("{n} issued invoice(s) wait for --post");
    }
}

pub(crate) fn run(
    cx: &mut Ctx<'_>,
    work: &Work,
    pl: &Plan<'_>,
    have: &Have,
    opts: &Options,
    rep: &mut Report,
) -> Result<(), String> {
    if !work.invoices.is_empty() && opts.only.is_none_or(Only::invoices) {
        let mut r = row("invoice+line", "invoice(+_line)");
        if !have.invoicing {
            r.note = "invoicing not installed: skipped".into();
        } else if opts.post {
            invoices(cx, pl, &mut r)?;
        } else {
            waiting_note(cx, pl, &mut r);
        }
        rep.rows.push(r);
    }
    if opts.only.is_some() {
        return Ok(());
    }
    if have.time {
        let finish = projects(cx, pl, have, rep)?;
        time(cx, pl, opts, rep)?;
        // A finished project takes no tasks and no time, so it is closed last.
        for id in finish {
            cx.call("projects_project.finish", json!({"id": id}))?;
        }
    } else if !work.entries.is_empty() {
        let mut r = row("time_entry", "timesheets_entry");
        r.note = "projects and timesheets not installed: skipped".into();
        rep.rows.push(r);
    }
    Ok(())
}

/// Returns the projects to finish once their time is in.
fn projects(
    cx: &mut Ctx<'_>,
    pl: &Plan<'_>,
    have: &Have,
    rep: &mut Report,
) -> Result<Vec<String>, String> {
    let mut r = row("project", "projects_project");
    let names = crate::existing(cx.app, "projects_project", "name");
    let parties: HashMap<String, String> = crate::existing(cx.app, "party", "name")
        .into_iter()
        .map(|(n, id)| (n.to_lowercase(), id))
        .collect();
    let home = cx.app.dispatcher.currency();
    let mut new: Vec<(&Project, J)> = vec![];
    for p in &pl.projects {
        let key = p.id.to_string();
        if cx.done("project", &key).is_some() {
            r.already += 1;
        } else if let Some(id) = names.get(&p.name) {
            cx.remember("project", &key, "projects_project", id, "")?;
            r.matched += 1;
        } else {
            let mut m = obj(&[("name", json!(p.name))]);
            let mut text = format!("Imported from OAS project {}", p.id);
            match parties.get(&p.client.to_lowercase()) {
                Some(id) => {
                    m.insert("customer_id".into(), json!(id));
                }
                None if !p.client.is_empty() => {
                    let _ = write!(text, "\nClient: {}", p.client);
                }
                None => {}
            }
            match p.hourly {
                Some(rate) if p.currency == home => {
                    m.insert("hourly_rate".into(), json!(rate));
                }
                Some(rate) => {
                    let _ = write!(text, "\nHourly rate: {rate} minor units {}", p.currency);
                    let kept = if have.description {
                        "the rate is only in the description"
                    } else {
                        "the rate is not carried"
                    };
                    rep.notes.push(format!(
                        "project {}: its rate is in {}, this instance uses {home}; {kept}",
                        p.name, p.currency
                    ));
                }
                None => {}
            }
            if let Some(line) = fixed_price(p) {
                let _ = write!(text, "\n{line}");
            }
            if have.description {
                m.insert("description".into(), json!(text));
            }
            new.push((p, nonempty(m)));
            r.new += 1;
        }
    }
    let ids = cx.bulk(
        "projects_project",
        Some("project"),
        new.iter()
            .map(|(p, j)| (p.id.to_string(), String::new(), j.clone()))
            .collect(),
    )?;
    let mut finish = vec![];
    for ((p, _), id) in new.iter().zip(&ids) {
        cx.call("projects_project.start", json!({"id": id}))?;
        if p.archived {
            finish.push(id.clone());
        }
    }
    // Time that comes to a project that was finished since: open it for this run.
    let late: BTreeSet<String> = pl
        .time
        .iter()
        .filter(|t| cx.done("time_entry", &t.e.id.to_string()).is_none())
        .filter_map(|t| Some(cx.done("project", &t.e.project.to_string())?.0.clone()))
        .filter(|id| cx.text("projects_project", id, "state") == "done")
        .collect();
    for id in late {
        cx.call("projects_project.reopen", json!({"id": id}))?;
        finish.push(id);
    }
    rep.rows.push(r);
    // One task per activity that has time on the project.
    let mut r = row("activity", "projects_task");
    let mut new = vec![];
    for (p, a) in &pl.tasks {
        let key = task_key(*p, a);
        if cx.done("activity", &key).is_some() {
            r.already += 1;
            continue;
        }
        let (pid, _) = cx
            .done("project", &p.to_string())
            .ok_or_else(|| format!("project id {p} was not imported"))?;
        let title = if a.is_empty() { "Time" } else { a.as_str() };
        new.push((
            key,
            String::new(),
            json!({"title": title, "project_id": pid}),
        ));
        r.new += 1;
    }
    cx.bulk("projects_task", Some("activity"), new)?;
    rep.rows.push(r);
    Ok(finish)
}

fn time(cx: &mut Ctx<'_>, pl: &Plan<'_>, opts: &Options, rep: &mut Report) -> Result<(), String> {
    let mut r = row("time_entry", "timesheets_entry");
    let hourly: HashSet<i64> = pl
        .projects
        .iter()
        .filter(|p| p.hourly.is_some())
        .map(|p| p.id)
        .collect();
    let mut new = vec![];
    for t in &pl.time {
        let key = t.e.id.to_string();
        if cx.done("time_entry", &key).is_some() {
            r.already += 1;
            continue;
        }
        let (task, _) = cx
            .done("activity", &task_key(t.e.project, &t.e.activity))
            .ok_or_else(|| format!("time entry {key}: its task was not imported"))?;
        // Zero minutes cannot be billed, and would stop the billing of the rest.
        let billable = t.minutes > 0 && (hourly.contains(&t.e.project) || t.e.invoice.is_some());
        new.push((
            key,
            t.e.hash(),
            json!({"task_id": task, "worker": cx.p.id, "worked_on": t.day,
                   "minutes": t.minutes, "billable": billable, "description": t.text}),
        ));
        r.new += 1;
    }
    cx.bulk("timesheets_entry", Some("time_entry"), new)?;
    // The links to the invoices, keyed by the entry as `time_billing` keys them.
    let backend = cx.app.store.backend();
    let mut ops = vec![];
    let mut linked = 0;
    let mut freed = 0;
    let mut left = 0;
    let mut billed = vec![];
    let ours: HashSet<String> = pl
        .invoices
        .iter()
        .filter_map(|i| Some(cx.done("invoice", &i.id.to_string())?.0.clone()))
        .collect();
    // A credit made in obop freed their time, to be billed again: it is not linked back.
    let credited: HashSet<&String> = ours
        .iter()
        .filter(|id| !own_credits(cx, id).is_empty())
        .collect();
    for t in &pl.time {
        let Some((eid, _)) = cx.done("time_entry", &t.e.id.to_string()) else {
            continue;
        };
        let link = cx.text("time_billing", eid, "invoice_id");
        // Only a finished invoice bills; before that the old link, if any, stands.
        let want = match t.e.invoice {
            Some(i) => match cx.done("invoice", &i.to_string()) {
                Some((iid, _)) if cx.text("invoice", iid, "state") == "posted" => iid.clone(),
                _ => continue,
            },
            None => String::new(),
        };
        if credited.contains(&want) {
            left += 1;
            continue;
        }
        if !want.is_empty() {
            billed.push(eid.clone());
        }
        if link == want {
            continue;
        }
        if !link.is_empty() {
            // A link to an invoice that was cancelled or is gone bills nothing and is taken over
            // (D122). Else: OAS frees the time of an invoice when its credit note is issued, and
            // a link to an invoice that was made in obop is not ours to change.
            let dead = !want.is_empty()
                && matches!(
                    cx.text("invoice", &link, "state").as_str(),
                    "" | "cancelled"
                );
            if !dead && (!opts.post || !ours.contains(&link)) {
                continue;
            }
            ops.push(Op::Delete {
                model: "time_billing".into(),
                id: eid.clone(),
            });
            if !dead {
                freed += 1;
            }
        }
        if !want.is_empty() {
            ops.push(Op::Insert {
                model: "time_billing".into(),
                id: eid.clone(),
                fields: fields(json!({"entry_id": eid, "invoice_id": want})),
            });
            linked += 1;
        }
    }
    if !ops.is_empty() {
        backend.apply(&ops)?;
    }
    if opts.post {
        // Billed time is final: approved entries cannot be changed.
        for id in &billed {
            if cx.text("timesheets_entry", id, "state") == "draft" {
                cx.call("timesheets_entry.submit", json!({"id": id}))?;
            }
            if cx.text("timesheets_entry", id, "state") == "submitted" {
                cx.call("timesheets_entry.approve", json!({"id": id}))?;
            }
        }
    }
    r.note = format!("{linked} linked to their invoice this run");
    if freed > 0 {
        let _ = write!(r.note, ", {freed} freed from a credited one");
    }
    if left > 0 {
        rep.notes.push(format!(
            "{left} time entr{} of an invoice that was credited in obop: left as obop has them (free to bill again, or billed anew), not linked back",
            if left == 1 { "y" } else { "ies" }
        ));
    }
    rep.rows.push(r);
    Ok(())
}

fn fields(v: J) -> Fields {
    match v {
        J::Object(m) => m.into_iter().collect(),
        _ => Fields::new(),
    }
}

/// The lines of an invoice as obop keeps them. The quantity is a whole number there, so a line
/// with a fraction becomes one unit at the line's amount, with the original in the text.
fn lines(i: &Invoice, id: &str) -> Result<Vec<J>, String> {
    i.lines
        .iter()
        .map(|l| {
            let (text, quantity, price) = if l.quantity % QUANTITY_SCALE == 0 {
                (
                    l.description.clone(),
                    l.quantity / QUANTITY_SCALE,
                    l.unit_price,
                )
            } else {
                (
                    format!(
                        "{} ({}.{:02} {} x {}.{:02})",
                        l.description,
                        l.quantity / QUANTITY_SCALE,
                        l.quantity % QUANTITY_SCALE,
                        l.unit,
                        l.unit_price / 100,
                        l.unit_price % 100
                    ),
                    1,
                    l.net()?,
                )
            };
            Ok(
                json!({"invoice_id": id, "description": text, "quantity": quantity,
                      "unit_price_minor": price * i.sign()}),
            )
        })
        .collect()
}

fn invoices(cx: &mut Ctx<'_>, pl: &Plan<'_>, r: &mut Row) -> Result<(), String> {
    let mut new = vec![];
    for i in &pl.invoices {
        let key = i.id.to_string();
        if cx.done("invoice", &key).is_some() {
            r.already += 1;
            continue;
        }
        let (party, _) = cx
            .done("customer", &i.customer.to_string())
            .ok_or_else(|| format!("invoice {}: its customer was not imported", i.label()))?;
        new.push((
            key,
            i.hash(),
            nonempty(obj(&[
                ("party_id", json!(party)),
                ("currency", json!(i.currency)),
                ("issue_date", json!(i.issue_date)),
                ("due_date", json!(i.due_date)),
                ("our_reference", json!(i.our_reference)),
                ("their_reference", json!(i.your_reference)),
                ("vat_percent", json!(i.vat_rate.to_string())),
            ])),
        ));
        r.new += 1;
    }
    cx.bulk("invoice", Some("invoice"), new)?;
    // What is still a draft was made now, or by a run that stopped before it was closed.
    let mut open = vec![];
    for i in &pl.invoices {
        if let Some((id, _)) = cx.done("invoice", &i.id.to_string())
            && cx.text("invoice", id, "state") == "draft"
        {
            open.push((*i, id.clone()));
        }
    }
    let mut have: HashMap<String, usize> = HashMap::new();
    for (_, f) in cx.app.store.backend().list("invoice_line")? {
        if let Some(m) = f.get("invoice_id").and_then(J::as_str) {
            *have.entry(m.to_string()).or_default() += 1;
        }
    }
    let mut new_lines = vec![];
    for (i, id) in &open {
        match have.get(id).copied().unwrap_or(0) {
            0 => new_lines.extend(
                lines(i, id)?
                    .into_iter()
                    .map(|l| (String::new(), String::new(), l)),
            ),
            n if n == i.lines.len() => {}
            n => {
                return Err(format!(
                    "invoice {}: its draft has {n} line(s) but OAS has {}; delete the lines by hand and run again",
                    i.label(),
                    i.lines.len()
                ));
            }
        }
    }
    cx.bulk("invoice_line", None, new_lines)?;
    for (i, id) in &open {
        close(cx, pl, i, id).map_err(|e| format!("invoice {}: {e}", i.label()))?;
    }
    for i in &pl.invoices {
        if let Some((id, _)) = cx.done("invoice", &i.id.to_string()) {
            link_late_voucher(cx, pl, i, id)?;
            // An earlier run closed it without them.
            let patch = kept(cx, i, id)?;
            if !patch.is_empty() && cx.text("invoice", id, "state") == "posted" {
                cx.app.store.backend().apply(&[Op::Merge {
                    model: "invoice".into(),
                    id: id.clone(),
                    patch,
                }])?;
            }
        }
    }
    if pl.offsets {
        // Before the file's credit notes: what a credit made in obop takes back stays with it.
        for i in &pl.invoices {
            if let Some((id, _)) = cx.done("invoice", &i.id.to_string()) {
                follow_credit(cx, i, id)?;
            }
        }
        for i in &pl.invoices {
            if let Some(o) = i.credits
                && let Some((original, _)) = cx.done("invoice", &o.to_string())
                && let Some((note, _)) = cx.done("invoice", &i.id.to_string())
            {
                // The voucher OAS booked the sale by, once obop holds its entry.
                let voucher = pl
                    .vouchers
                    .get(&o)
                    .and_then(|v| cx.done("voucher", &v.to_string()))
                    .map(|x| x.0.as_str());
                offset_lines(cx, original, note, voucher)?;
            }
        }
    }
    Ok(())
}

/// What a posted invoice keeps on itself (D122), which `invoice.post` and `invoice_credit.create`
/// set and the import does not run: the customer's name and VAT number as OAS saved them when it
/// issued the invoice, and for a credit note the invoice it credits. Only what the record lacks.
fn kept(cx: &Ctx<'_>, i: &Invoice, id: &str) -> Result<Fields, String> {
    let mut out = Fields::new();
    if cx.text("invoice", id, "customer_name").is_empty()
        && let Some(name) = i.printed("name")
    {
        out.insert("customer_name".into(), J::from(name));
        if let Some(vat) = i.printed("vat_number") {
            out.insert("customer_tax_id".into(), J::from(vat));
        }
    }
    if let Some(o) = i.credits
        && cx.text("invoice", id, "credit_of").is_empty()
    {
        let (original, _) = cx
            .done("invoice", &o.to_string())
            .ok_or("the invoice it credits was not imported")?;
        out.insert("credit_of".into(), J::from(original.as_str()));
    }
    Ok(out)
}

/// Mark the items of a credit note's entry as taking back those of the invoice it credits, as
/// `invoice_credit.create` does (D123), so that neither side is listed as an open item. The sale is
/// that of `voucher` when obop holds it, whatever entry the invoice is linked to, except a carried
/// draft that was posted: the link stays on it, and the report says to reverse the voucher's entry.
fn offset_lines(
    cx: &Ctx<'_>,
    original: &str,
    note: &str,
    voucher: Option<&str>,
) -> Result<(), String> {
    let backend = cx.app.store.backend();
    // A standing entry and its state.
    let standing = |entry: Option<String>| {
        entry.and_then(|e| {
            let state = cx.text("accounting_move", &e, "state");
            matches!(state.as_str(), "draft" | "posted").then_some((e, state))
        })
    };
    let entry_of = |invoice: &str| -> Result<Option<(String, String)>, String> {
        let link = backend.get("invoice_posting", invoice)?;
        Ok(standing(link.and_then(|l| {
            Some(l.get("move_id")?.as_str()?.to_string())
        })))
    };
    let linked = entry_of(original)?;
    let kept = linked.as_ref().is_some_and(|(entry, state)| {
        state == "posted"
            && cx
                .ledger
                .iter()
                .any(|((table, _), (e, _))| table == drafts::TABLE && e == entry)
    });
    let sale = match standing(voucher.map(String::from)) {
        Some(sale) if !kept => Some(sale),
        _ => linked,
    };
    let (Some((sale, _)), Some((back, state))) = (sale, entry_of(note)?) else {
        return Ok(());
    };
    mark_items(cx, &sale, &back, &state)
}

/// Mark the items of the entry `back`, whose state is `state`, as taking back those of the entry
/// `sale`.
fn mark_items(cx: &Ctx<'_>, sale: &str, back: &str, state: &str) -> Result<(), String> {
    let backend = cx.app.store.backend();
    let items = |entry: &str| backend.find("accounting_move_line", "move_id", &J::from(entry));
    let (sale, mut back) = (items(sale)?, items(back)?);
    let ours: HashSet<String> = back.iter().map(|(id, _)| id.clone()).collect();
    // The marks of carried drafts are the import's own, which a later run moves to the vouchers.
    let carried: HashSet<&str> = cx
        .ledger
        .iter()
        .filter(|((table, _), _)| table == drafts::TABLE)
        .map(|(_, (entry, _))| entry.as_str())
        .collect();
    let amount = |f: &Fields, k: &str| f.get(k).and_then(J::as_i64).unwrap_or(0);
    let mut ops = vec![];
    for (sold, line) in sale {
        // A credit made in obop that still stands has taken this item back: its mark stays.
        let by = line.get("credited_by_line_id").and_then(J::as_str);
        if let Some(by) = by.filter(|by| !ours.contains(*by))
            && let Some(other) = backend.get("accounting_move_line", by)?
            && let Some(entry) = other.get("move_id").and_then(J::as_str)
            && !carried.contains(entry)
            && stands(cx, entry)
        {
            continue;
        }
        let Some(n) = back.iter().position(|(_, c)| {
            c.get("account_id") == line.get("account_id")
                && amount(c, "debit") == amount(&line, "credit")
                && amount(c, "credit") == amount(&line, "debit")
        }) else {
            continue;
        };
        let (taken, credit) = back.remove(n);
        if line.get("credited_by_line_id").and_then(J::as_str) == Some(taken.as_str())
            && credit.get("settles_line_id").and_then(J::as_str) == Some(sold.as_str())
        {
            continue;
        }
        ops.push(Op::Merge {
            model: "accounting_move_line".into(),
            id: taken.clone(),
            patch: fields(json!({"settles_line_id": sold})),
        });
        ops.push(Op::Merge {
            model: "accounting_move_line".into(),
            id: sold,
            patch: fields(json!({"credited_by_line_id": taken, "credited_state": state})),
        });
    }
    if !ops.is_empty() {
        backend.apply(&ops)?;
    }
    Ok(())
}

/// Move the marks of a credit made in obop to the entry of the invoice record `record`, when the
/// link has left the carried draft the credit was made against: that draft is to be cancelled, and
/// the credit has to take back the items of the entry that stays.
fn follow_credit(cx: &Ctx<'_>, i: &Invoice, record: &str) -> Result<(), String> {
    let Some((draft, _)) = i
        .ledger_draft
        .and_then(|d| cx.done(drafts::TABLE, &d.to_string()))
    else {
        return Ok(());
    };
    let backend = cx.app.store.backend();
    let sale = backend
        .get("invoice_posting", record)?
        .and_then(|l| Some(l.get("move_id")?.as_str()?.to_string()))
        .filter(|sale| sale != draft && stands(cx, sale));
    let Some(sale) = sale else {
        return Ok(());
    };
    let lines = |entry: &str| backend.find("accounting_move_line", "move_id", &J::from(entry));
    let of_draft: HashSet<String> = lines(draft)?.into_iter().map(|(id, _)| id).collect();
    for back in books::own_credit_entries(cx, record)? {
        let taken_from_draft = lines(&back)?.iter().any(|(_, l)| {
            l.get("settles_line_id")
                .and_then(J::as_str)
                .is_some_and(|line| of_draft.contains(line))
        });
        let state = cx.text("accounting_move", &back, "state");
        if taken_from_draft && matches!(state.as_str(), "draft" | "posted") {
            mark_items(cx, &sale, &back, &state)?;
        }
    }
    Ok(())
}

/// Whether `entry` is the carried entry of the invoice's own ledger draft and still a draft.
pub(crate) fn unposted_draft_of(cx: &Ctx<'_>, i: &Invoice, entry: &str) -> bool {
    i.ledger_draft
        .and_then(|d| cx.done(drafts::TABLE, &d.to_string()))
        .is_some_and(|(e, _)| e == entry)
        && cx.text("accounting_move", entry, "state") == "draft"
}

/// The imported move of an invoice: its voucher's, else the draft entry of its ledger draft.
fn move_of(cx: &Ctx<'_>, pl: &Plan<'_>, i: &Invoice) -> Option<String> {
    // The voucher OAS booked it by, once obop holds its entry. With `--only` it may not yet, and
    // then the carried draft stands for the sale until it does ([`link_late_voucher`]).
    if let Some((id, _)) = pl
        .vouchers
        .get(&i.id)
        .and_then(|v| cx.done("voucher", &v.to_string()))
    {
        return Some(id.clone());
    }
    let (id, _) = cx.done(drafts::TABLE, &i.ledger_draft?.to_string())?;
    matches!(
        cx.text("accounting_move", id, "state").as_str(),
        "draft" | "posted"
    )
    .then(|| id.clone())
}

/// Link an invoice of an earlier run to its voucher, when OAS approved the ledger draft only
/// afterwards. An invoice whose entry stands, also one booked in obop, is left alone, except the
/// unposted carried draft of its own sale once obop holds the voucher's entry: the draft is then
/// cancelled, and the link must not go with it. That draft keeps the link while something is booked
/// against it ([`books::link_change`]). A link to an entry that books nothing moves on.
fn link_late_voucher(cx: &Ctx<'_>, pl: &Plan<'_>, i: &Invoice, id: &str) -> Result<(), String> {
    let Some(mid) = move_of(cx, pl, i) else {
        return Ok(());
    };
    let backend = cx.app.store.backend();
    let mut ops = vec![];
    if let Some(link) = backend.get("invoice_posting", id)? {
        let old = link.get("move_id").and_then(J::as_str).unwrap_or_default();
        let voucher = pl
            .vouchers
            .get(&i.id)
            .and_then(|v| cx.done("voucher", &v.to_string()));
        let to_voucher = voucher.is_some_and(|(e, _)| *e == mid);
        if books::link_change(cx, i, old, &mid, to_voucher)? != Link::Move {
            return Ok(());
        }
        ops.push(Op::Delete {
            model: "invoice_posting".into(),
            id: id.into(),
        });
    }
    ops.push(Op::Insert {
        model: "invoice_posting".into(),
        id: id.into(),
        fields: fields(json!({"invoice_id": id, "move_id": mid})),
    });
    if i.credits.is_some() && backend.get("invoice_credit", id)?.is_some() {
        ops.push(Op::Merge {
            model: "invoice_credit".into(),
            id: id.into(),
            patch: fields(json!({"move_id": mid})),
        });
    }
    backend.apply(&ops).map_err(|e| e.to_string())
}

/// Make the draft the issued invoice it was in OAS, in one batch.
fn close(cx: &Ctx<'_>, pl: &Plan<'_>, i: &Invoice, id: &str) -> Result<(), String> {
    let (net, vat) = (i.net()?, i.vat()?);
    let insert = |model: &str, v: J| Op::Insert {
        model: model.into(),
        id: id.into(),
        fields: fields(v),
    };
    let snapshot: J = serde_json::from_str(&i.snapshot).unwrap_or_default();
    let units: Vec<&str> = i.lines.iter().map(|l| l.unit.as_str()).collect();
    let mut patch = fields(json!({"state": "posted", "number": i.label()}));
    patch.extend(kept(cx, i, id)?);
    let mut ops = vec![
        Op::Merge {
            model: "invoice".into(),
            id: id.into(),
            patch,
        },
        insert(
            ORIGINAL_MODEL,
            json!({"invoice_id": id, "source": cx.source, "oas_id": i.id, "number": i.label(),
                   "vat_rate": i.vat_rate, "net": net, "vat": vat, "gross": net + vat,
                   "currency": i.currency, "service_date": i.service_date, "notes": i.notes,
                   "units": units, "customer": snapshot, "created_by": i.created_by,
                   "issued_by": i.issued_by, "issued_at": i.issued_at}),
        ),
    ];
    let mid = move_of(cx, pl, i);
    if let Some(m) = &mid {
        ops.push(insert(
            "invoice_posting",
            json!({"invoice_id": id, "move_id": m}),
        ));
    }
    if let Some(o) = i.credits {
        let (original, _) = cx
            .done("invoice", &o.to_string())
            .ok_or("the invoice it credits was not imported")?;
        let mut link = json!({"original_id": original, "credit_invoice_id": id});
        if let Some(m) = &mid {
            link["move_id"] = json!(m);
        }
        ops.push(insert("invoice_credit", link));
    }
    cx.app
        .store
        .backend()
        .apply(&ops)
        .map_err(|e| e.to_string())
}

/// Compare what obop now holds with the file: number, state and total of every invoice, and the
/// minutes and the billing link of every time entry.
pub(crate) fn verify(cx: &Ctx<'_>, pl: &Plan<'_>) -> Result<Option<String>, String> {
    let backend = cx.app.store.backend();
    let mut diffs = vec![];
    let mut sums: HashMap<String, i64> = HashMap::new();
    for (_, f) in backend.list("invoice_line")? {
        let n = |k: &str| f.get(k).and_then(J::as_i64).unwrap_or(0);
        if let Some(i) = f.get("invoice_id").and_then(J::as_str) {
            *sums.entry(i.to_string()).or_default() += n("quantity") * n("unit_price_minor");
        }
    }
    let (mut count, mut totals) = (0, BTreeMap::<&str, i64>::new());
    for i in &pl.invoices {
        let Some((id, _)) = cx.done("invoice", &i.id.to_string()) else {
            continue;
        };
        let (want, got) = (i.net()?, sums.get(id).copied().unwrap_or(0));
        let label = i.label();
        if want != got {
            diffs.push(format!("invoice {label}: OAS net {want}, obop {got}"));
        }
        let (number, state) = (
            cx.text("invoice", id, "number"),
            cx.text("invoice", id, "state"),
        );
        if number != label || state != "posted" {
            diffs.push(format!("invoice {label} is {state} with number {number:?}"));
        }
        count += 1;
        *totals.entry(&i.currency).or_default() += got;
    }
    let (mut entries, mut total) = (0, 0);
    for t in &pl.time {
        let Some((id, hash)) = cx.done("time_entry", &t.e.id.to_string()) else {
            continue;
        };
        let rec = backend.get("timesheets_entry", id)?.unwrap_or_default();
        let got = rec.get("minutes").and_then(J::as_i64).unwrap_or(0);
        // An entry that changed in OAS afterwards was reported; it is not a difference.
        if *hash == t.e.hash() && got != t.minutes {
            diffs.push(format!(
                "time entry {}: OAS {} minute(s), obop {got}",
                t.e.id, t.minutes
            ));
        }
        // The time of an invoice credited in obop is obop's to link.
        if let Some(i) = t.e.invoice
            && let Some((iid, _)) = cx.done("invoice", &i.to_string())
            && cx.text("time_billing", id, "invoice_id") != *iid
            && own_credits(cx, iid).is_empty()
        {
            diffs.push(format!(
                "time entry {} is not linked to its invoice",
                t.e.id
            ));
        }
        entries += 1;
        total += got;
    }
    if !diffs.is_empty() {
        return Err(format!(
            "INVOICES OR TIME DIFFER from OAS ({} difference(s)); first: {}",
            diffs.len(),
            diffs.iter().take(5).cloned().collect::<Vec<_>>().join("; ")
        ));
    }
    if count == 0 && entries == 0 {
        return Ok(None);
    }
    let totals: Vec<String> = totals.iter().map(|(c, n)| format!("{n} {c}")).collect();
    let mut line = format!(
        "{count} invoice(s) equal OAS (net {} in minor units)",
        if totals.is_empty() {
            "0".into()
        } else {
            totals.join(", ")
        }
    );
    if !pl.time_left_out {
        let _ = write!(
            line,
            "; {entries} time entr{} equal OAS ({total} minutes)",
            if entries == 1 { "y" } else { "ies" }
        );
    }
    Ok(Some(line))
}
