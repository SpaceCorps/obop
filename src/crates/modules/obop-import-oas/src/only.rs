//! `--only`: carry just the issued invoices and/or the unapproved drafts into an instance whose
//! books came another way, for example the accounts and approved vouchers by an SIE import and the
//! customers, projects, time and company by the bulk commands. Nothing else is written: no
//! voucher, company, account or journal of the books, no project, task, time entry, billing link
//! or document.
//!
//! - Accounts are matched by code and never made: a draft line whose account obop lacks stops the
//!   run.
//! - Only the customers of the invoices are taken. They are matched by name as in a full run and
//!   made only when no party has the name.
//! - An invoice is made as in a full run. No voucher is imported here: an invoice whose sale OAS
//!   booked is linked to the voucher's entry when obop holds it already (as `sie import` of the
//!   same books makes it). Without it, it is linked to the draft entry of its ledger draft when
//!   that is carried, and a later run moves the link to the voucher once obop holds it, unless
//!   something is booked against the draft. Otherwise it gets no link and is named in the report.
//!   Which voucher is an invoice's, and what obop holds of it, is in `books.rs`. The report says
//!   that billed time is not linked.
//! - The invoices, and the parties they need, are made only with `--post`, as in a full run.
//! - A carried draft that OAS approved since is not taken over: that writes a voucher.
//! - The check of the trial balance in a full run needs every voucher in the import map, so a note
//!   says instead whether the posted entries of obop add up to the balance of the file.

use crate::books::{self, Books, Held, Link};
use crate::source::{self, Customer};
use crate::work::Work;
use crate::{Ctx, Have, Oas, Options, Report, Row, drafts, existing, move_lines, work_import};
use serde_json::Value as J;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;

/// The parts of the file that `--only` names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Only {
    Invoices,
    Drafts,
    InvoicesAndDrafts,
}

impl Only {
    /// A comma list of `invoices` and `drafts`; anything else, or nothing, is refused.
    pub fn parse(list: &str) -> Result<Self, String> {
        let (mut invoices, mut drafts) = (false, false);
        for part in list.split(',') {
            match part.trim() {
                "invoices" => invoices = true,
                "drafts" => drafts = true,
                _ => {
                    return Err(format!(
                        "--only takes a comma list of invoices and drafts (--only invoices,drafts), not {list:?}"
                    ));
                }
            }
        }
        Ok(if invoices && drafts {
            Self::InvoicesAndDrafts
        } else if invoices {
            Self::Invoices
        } else {
            Self::Drafts
        })
    }

    pub fn invoices(self) -> bool {
        self != Self::Drafts
    }

    pub fn drafts(self) -> bool {
        self != Self::Invoices
    }
}

impl std::fmt::Display for Only {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Invoices => "invoices",
            Self::Drafts => "drafts",
            Self::InvoicesAndDrafts => "invoices,drafts",
        })
    }
}

/// What was read from the file and found on the instance.
pub(crate) struct Input<'a> {
    pub oas: &'a Oas,
    pub work: &'a Work,
    pub conn: &'a rusqlite::Connection,
    pub have: &'a Have,
    pub have_work: &'a work_import::Have,
}

/// What happens to the parties of the invoices.
#[derive(Default)]
struct Parties<'a> {
    already: usize,
    matched: Vec<(&'a Customer, String)>,
    new: Vec<&'a Customer>,
    /// Customers of invoices that wait for `--post`.
    waiting: usize,
}

/// The whole of an `--only` run, from the report of what is left out to the check.
#[allow(
    clippy::result_large_err,
    reason = "the report is the answer in both cases, as of `import`"
)]
pub(crate) fn import(
    mut cx: Ctx<'_>,
    only: Only,
    input: Input<'_>,
    opts: &Options,
    mut rep: Report,
) -> Result<Report, Report> {
    let Input {
        oas,
        work,
        conn,
        have,
        have_work,
    } = input;
    let mut problems: Vec<String> = vec![];
    if opts.drafts && !only.drafts() {
        problems.push(format!(
            "--drafts does not go with --only {only}: name drafts in the list"
        ));
    }
    // The list, not the flag, says whether the drafts are carried.
    let opts = &Options {
        drafts: only.drafts(),
        ..opts.clone()
    };
    rep.only = Some(only);
    skipped(&cx, oas, work, only, &mut rep);
    if opts.default_account_types || opts.account_types.is_some() || opts.documents.is_some() {
        rep.notes.push(
            "--documents, --default-account-types and --account-types have no effect with --only: no receipts and no accounts are imported".into(),
        );
    }
    if opts.post && !only.invoices() {
        rep.notes
            .push("--post has no effect with --only drafts: drafts are never posted".into());
    }
    if !have.accounting {
        problems.push(crate::NO_ACCOUNTING.into());
    }
    if only.invoices() && !have_work.invoicing {
        problems.push(
            "the invoicing package is not installed here: --only invoices has nowhere to put them"
                .into(),
        );
    }
    crate::check_file(&cx, oas, opts, &mut problems, &mut rep.notes);
    if opts.post && only.invoices() && !(cx.p.is_person() && cx.p.allows("accounting.approver")) {
        problems.push(
            "--post closes the imported invoices as posted, which only a signed-in person with the accounting.approver group may do (not an agent, not a scoped token)".into(),
        );
    }
    crate::currency_note(cx.app, oas, work, &mut rep.notes);
    let taken = crate::references(cx.app);
    let dp = drafts::plan(&cx, oas, work, opts, &taken, &mut problems, &mut rep.notes);
    if only.drafts() {
        check_accounts(&cx, oas, &dp, &mut problems);
        if journal_row(&cx, &dp).is_some_and(|r| r.new > 0) && !cx.p.allows("accounting.manager") {
            problems.push(format!(
                "the journal {} of the drafts has to be made, which needs the accounting.manager group",
                drafts::JOURNAL_CODE
            ));
        }
    }
    // After the drafts, which must not take these entries for ones a full run made.
    let (mut held, mut books) = (vec![], None);
    if only.invoices() {
        let read = Books::read(&cx).and_then(|b| {
            held = held_vouchers(&mut cx, oas, work, &b)?;
            Ok(b)
        });
        match read {
            Ok(b) => books = Some(b),
            Err(e) => problems.push(e),
        }
    }
    let plan = work_import::plan(
        &cx,
        oas,
        work,
        have_work,
        opts,
        &mut problems,
        &mut rep.notes,
    );
    let parties = if only.invoices() {
        if let Some(books) = &books {
            invoice_notes(&cx, oas, work, &plan, opts, books, &mut rep.notes);
        }
        parties(&cx, oas, &plan, opts, &mut problems, &mut rep.notes)
    } else {
        unlinked_note(&cx, oas, work, &dp, &mut rep.notes);
        Parties::default()
    };
    match balance_note(&cx, conn) {
        Ok(note) => rep.notes.push(note),
        Err(e) => problems.push(e),
    }
    let mut planned = Report::default();
    rows(&cx, oas, only, &dp, &parties, &mut planned);
    // What the held vouchers do to the links, told as done only when this run writes them.
    let written = opts.post && !opts.dry_run && problems.is_empty();
    let link_notes = held_notes(&cx, work, &held, written).unwrap_or_else(|e| {
        problems.push(e);
        vec![]
    });
    if !problems.is_empty() || opts.dry_run {
        rep.notes.extend(link_notes);
        rep.rows.append(&mut planned.rows);
        work_import::dry_rows(&cx, work, &plan, have_work, opts, &mut rep);
        rep.problems = problems;
        return if rep.problems.is_empty() {
            Ok(rep)
        } else {
            Err(rep)
        };
    }

    // ---- the run ---------------------------------------------------------------------------
    let written = write_parties(&mut cx, &parties)
        .and_then(|()| {
            if only.drafts() {
                write_drafts(&mut cx, oas, &dp)
            } else {
                Ok(())
            }
        })
        .and_then(|()| work_import::run(&mut cx, work, &plan, have_work, opts, &mut rep));
    if let Err(e) = written {
        rep.problems.push(e);
        return Err(rep);
    }
    rep.notes.extend(link_notes);
    rep.rows.splice(0..0, planned.rows);
    let checked = work_import::verify(&cx, &plan).and_then(|invoices| {
        Ok([
            invoices,
            drafts::verify(&cx, oas, &dp, opts, &mut rep.notes)?,
        ])
    });
    match checked {
        Ok(lines) => {
            let lines: Vec<String> = lines.into_iter().flatten().collect();
            rep.verified = (!lines.is_empty()).then(|| lines.join("; "));
            Ok(rep)
        }
        Err(e) => {
            rep.problems.push(e);
            Err(rep)
        }
    }
}

/// The tables of the file that this run does not take, counted.
fn skipped(cx: &Ctx<'_>, oas: &Oas, work: &Work, only: Only, rep: &mut Report) {
    for (t, n) in &oas.tables {
        let why = match t.as_str() {
            "company" => "left out by --only",
            "account" => "left out by --only: accounts are matched by code, none is created",
            "voucher" | "entry" => {
                "left out by --only: no voucher is written, the books must be in obop already"
            }
            "document" | "document_meta" | "voucher_document" => "left out by --only: no receipts",
            "project" | "activity" | "time_entry" => "left out by --only: no projects or time",
            "invoiced_entry" => "left out by --only: billed time is not linked to its invoice",
            "customer" if only.invoices() => continue,
            "customer" => "left out by --only",
            "invoice" | "invoice_line" | "invoice_customer" | "invoice_credit"
                if only.invoices() =>
            {
                continue;
            }
            "invoice" | "invoice_line" | "invoice_customer" | "invoice_credit" => {
                "left out by --only (add invoices to the list)"
            }
            "draft" | "draft_line" if only.drafts() => continue,
            "draft" | "draft_line" => "left out by --only (add drafts to the list)",
            _ => crate::skip_reason(t),
        };
        rep.skipped.push((t.clone(), *n, why.into()));
    }
    if only.invoices() {
        let wanted: HashSet<i64> = work
            .invoices
            .iter()
            .filter(|i| i.issued)
            .map(|i| i.customer)
            .collect();
        let left = oas
            .customers
            .iter()
            .filter(|c| !wanted.contains(&c.id) && cx.done("customer", &c.id.to_string()).is_none())
            .count();
        if left > 0 {
            rep.skipped.push((
                "customer".into(),
                left as i64,
                "--only takes only the customers of the issued invoices".into(),
            ));
        }
    }
}

/// The accounts the lines of the drafts need: this mode never creates one.
fn check_accounts(cx: &Ctx<'_>, oas: &Oas, dp: &drafts::Plan<'_>, problems: &mut Vec<String>) {
    let lined = match lined_moves(cx) {
        Ok(l) => l,
        Err(e) => {
            problems.push(e);
            return;
        }
    };
    let codes = existing(cx.app, "accounting_account", "code");
    let (mut missing, mut needing) = (BTreeSet::new(), BTreeSet::new());
    for d in &oas.drafts {
        let writes = dp.new.iter().any(|n| n.id == d.id)
            || cx
                .done(drafts::TABLE, &d.id.to_string())
                .is_some_and(|(entry, _)| unfinished(cx, &lined, entry));
        if !writes {
            continue;
        }
        for (account, ..) in &d.lines {
            if !codes.contains_key(&account.to_string()) {
                missing.insert(*account);
                needing.insert(d.id);
            }
        }
    }
    if !missing.is_empty() {
        let list = |s: &BTreeSet<i64>| {
            s.iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        };
        problems.push(format!(
            "obop has no account with code {} (needed by the lines of OAS draft(s) {}): --only creates no accounts. Import the books first (the accounts and approved vouchers, for example with `obop sie import`), then run again",
            list(&missing),
            list(&needing)
        ));
    }
}

/// An issued invoice whose voucher obop holds as an entry.
struct Linked {
    invoice: i64,
    label: String,
    voucher: String,
    entry: String,
}

/// The link an imported invoice has now, when its entry stands.
fn standing_link(cx: &Ctx<'_>, invoice: i64) -> Option<String> {
    let (record, _) = cx.done("invoice", &invoice.to_string())?;
    let link = cx
        .app
        .store
        .backend()
        .get("invoice_posting", record)
        .ok()
        .flatten()?;
    let entry = link.get("move_id")?.as_str()?.to_string();
    work_import::stands(cx, &entry).then_some(entry)
}

/// What the held vouchers do to the links: an invoice without a standing link gets one, and one on
/// the unposted draft of its own sale moves to the voucher's entry unless something is booked
/// against that draft; `written` says that this run does it. An invoice that stays where it is
/// (linked already, or booked apart, which is warned about) is not named.
fn held_notes(
    cx: &Ctx<'_>,
    work: &Work,
    held: &[Linked],
    written: bool,
) -> Result<Vec<String>, String> {
    let (mut links, mut moves, mut tied) = (vec![], vec![], vec![]);
    for h in held {
        let of = format!("{} (voucher {})", h.label, h.voucher);
        let Some(i) = work.invoices.iter().find(|i| i.id == h.invoice) else {
            continue;
        };
        match standing_link(cx, h.invoice) {
            None => links.push(of),
            Some(old) => match books::link_change(cx, i, &old, &h.entry, true)? {
                Link::Move => moves.push(of),
                Link::Tied => tied.push(of),
                Link::Keep => {}
            },
        }
    }
    let mut notes = vec![];
    if !links.is_empty() {
        notes.push(format!(
            "the sale of {} invoice(s) is in obop already, as the entry of its voucher (same journal, reference, date and lines), {} {}",
            links.len(),
            if written {
                "so the invoice is linked to it:"
            } else {
                "and a run with --post links the invoice to it:"
            },
            links.join(", ")
        ));
    }
    if !moves.is_empty() {
        notes.push(format!(
            "{} invoice(s) are on the entry of their unapproved draft, but obop holds their voucher now: {} {}; cancel the draft entries{}, posting one would book the sale twice",
            moves.len(),
            if written {
                "their link moves to the voucher's entry:"
            } else {
                "a run with --post moves their link to the voucher's entry:"
            },
            moves.join(", "),
            if written { "" } else { " once it has moved" }
        ));
    }
    if !tied.is_empty() {
        notes.push(format!(
            "{} invoice(s) stay on the entry of their unapproved draft although obop holds their voucher, because a bank transaction or a payment made in obop is booked against that entry: do not post it; take the payment or the match back, run this again with --only invoices,drafts --post, and then cancel the draft entry: {}",
            tied.len(),
            tied.join(", ")
        ));
    }
    Ok(notes)
}

/// The sale vouchers of the issued invoices that obop holds already ([`Books::of`]). They go into
/// the ledger of this run only, so that their invoices are linked as a full run links them; the
/// import map is left alone. Returns what was found, for the report.
fn held_vouchers(
    cx: &mut Ctx<'_>,
    oas: &Oas,
    work: &Work,
    books: &Books,
) -> Result<Vec<Linked>, String> {
    let customers: HashMap<i64, &str> = oas
        .customers
        .iter()
        .map(|c| (c.id, c.name.as_str()))
        .collect();
    let (mut found, mut held) = (vec![], vec![]);
    for i in work.invoices.iter().filter(|i| i.issued) {
        let name = customers.get(&i.customer).copied().unwrap_or_default();
        let Some(v) = books::sale(cx, oas, i, name)
            .one()
            .and_then(|id| oas.vouchers.iter().find(|v| v.id == id))
        else {
            continue;
        };
        if cx.done("voucher", &v.id.to_string()).is_some() {
            continue;
        }
        if let Held::Entry(entry) = books.of(cx, v) {
            held.push((v.id.to_string(), entry.clone(), v.hash.clone()));
            found.push(Linked {
                invoice: i.id,
                label: i.label(),
                voucher: v.reference(),
                entry,
            });
        }
    }
    for (voucher, entry, hash) in held {
        cx.ledger
            .insert(("voucher".to_string(), voucher), (entry, hash));
    }
    Ok(found)
}

/// The entries that have lines.
fn lined_moves(cx: &Ctx<'_>) -> Result<HashSet<String>, String> {
    Ok(cx
        .app
        .store
        .backend()
        .list("accounting_move_line")
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter_map(|(_, f)| f.get("move_id").and_then(J::as_str).map(String::from))
        .collect())
}

/// A draft entry that waits for its lines: an interrupted run left it, or this run makes it.
fn unfinished(cx: &Ctx<'_>, lined: &HashSet<String>, entry: &str) -> bool {
    !lined.contains(entry) && cx.text("accounting_move", entry, "state") == "draft"
}

/// The customers of the issued invoices: matched to the party of their name, or made.
fn parties<'a>(
    cx: &Ctx<'_>,
    oas: &'a Oas,
    plan: &work_import::Plan<'_>,
    opts: &Options,
    problems: &mut Vec<String>,
    notes: &mut Vec<String>,
) -> Parties<'a> {
    let of_invoices: HashSet<i64> = plan.invoices.iter().map(|i| i.customer).collect();
    // A party is needed for an invoice that is not in obop yet.
    let pending: HashSet<i64> = plan
        .invoices
        .iter()
        .filter(|i| cx.done("invoice", &i.id.to_string()).is_none())
        .map(|i| i.customer)
        .collect();
    let free = crate::free_parties(cx);
    let mut named: HashMap<&str, usize> = HashMap::new();
    for c in &oas.customers {
        *named.entry(&c.name).or_default() += 1;
    }
    let mut out = Parties::default();
    let mut unsure = BTreeSet::new();
    for c in oas.customers.iter().filter(|c| of_invoices.contains(&c.id)) {
        if cx.done("customer", &c.id.to_string()).is_some() {
            out.already += 1;
            continue;
        }
        if !pending.contains(&c.id) {
            continue;
        }
        match free.get(&c.name).map(Vec::as_slice) {
            None => out.new.push(c),
            Some([party]) if named[c.name.as_str()] == 1 => out.matched.push((c, party.clone())),
            Some(_) => {
                unsure.insert(c.name.as_str());
            }
        }
    }
    if !unsure.is_empty() {
        let message = format!(
            "more than one party or OAS customer is named {}, so the importer cannot tell which party the invoices are for, and --only creates a party only when none has the name: make the names unique (in obop or in OAS) and run again",
            unsure.iter().copied().collect::<Vec<_>>().join(", ")
        );
        if opts.post {
            problems.push(message);
        } else {
            notes.push(message);
        }
    }
    if !opts.post {
        out.waiting = out.matched.len() + out.new.len() + unsure.len();
        out.matched.clear();
        out.new.clear();
        return out;
    }
    if !out.matched.is_empty() {
        let names: Vec<&str> = out.matched.iter().map(|(c, _)| c.name.as_str()).collect();
        notes.push(crate::matched_note(&names));
    }
    if out.new.iter().any(|c| crate::has_details(c)) {
        notes.push(crate::DETAILS_NOTE.into());
    }
    out
}

/// What this run leaves unlinked in the invoices it makes.
fn invoice_notes(
    cx: &Ctx<'_>,
    oas: &Oas,
    work: &Work,
    plan: &work_import::Plan<'_>,
    opts: &Options,
    books: &Books,
    notes: &mut Vec<String>,
) {
    if plan.invoices.is_empty() {
        return;
    }
    // The invoices whose voucher obop does not hold: on a draft until it does, or nowhere; and
    // those it holds in a way the importer cannot tell apart.
    let (mut booked, mut waiting, mut unclear) = (vec![], vec![], vec![]);
    for i in &plan.invoices {
        let Some(v) = plan.vouchers.get(&i.id) else {
            continue;
        };
        if cx.done("voucher", &v.to_string()).is_some() {
            continue;
        }
        let Some(voucher) = oas.vouchers.iter().find(|x| x.id == *v) else {
            continue;
        };
        let of = format!("{} (voucher {})", i.label(), voucher.reference());
        if books.of(cx, voucher) == Held::Unclear {
            unclear.push(of);
            continue;
        }
        let carried = i
            .ledger_draft
            .and_then(|d| cx.done(drafts::TABLE, &d.to_string()))
            .map(|(entry, _)| cx.text("accounting_move", entry, "state"));
        match (standing_link(cx, i.id), carried.as_deref()) {
            (Some(link), _) if work_import::unposted_draft_of(cx, i, &link) => waiting.push(of),
            // Booked apart, or on its posted draft: the notes of the drafts say so.
            (Some(_), _) | (None, Some("posted")) => {}
            (None, Some("draft")) => waiting.push(of),
            (None, None)
                if opts.drafts && oas.drafts.iter().any(|d| Some(d.id) == i.ledger_draft) =>
            {
                waiting.push(of);
            }
            (None, _) => booked.push(of),
        }
    }
    if !unclear.is_empty() {
        notes.push(format!(
            "WARNING: {} invoice(s) are booked in OAS by a voucher that obop holds another way (an entry of its number with another date or other lines, more than one, or one that books nothing): check the books before anything else; do not book them in obop, and where one is linked to its draft entry, neither post nor cancel that entry: {}",
            unclear.len(),
            unclear.join(", ")
        ));
    }
    if !waiting.is_empty() {
        notes.push(format!(
            "{} invoice(s) are booked in OAS by a voucher that obop does not hold yet and are linked to the entry of their unapproved draft{}: import the books, run this again with --only invoices,drafts --post (which moves each link to its voucher), then cancel the draft entries: {}",
            waiting.len(),
            if opts.post { "" } else { " (with --post)" },
            waiting.join(", ")
        ));
    }
    if !booked.is_empty() {
        notes.push(format!(
            "WARNING: {} invoice(s) are booked in OAS by a voucher whose entry obop does not hold (none with that journal and number), so they get no link to it and show as not booked; do not book them in obop (Book to ledger, or invoice_posting.create_move, which bank matching asks for when an invoice has no move, would book a sale twice): {}",
            booked.len(),
            booked.join(", ")
        ));
    }
    let ids: HashSet<i64> = plan.invoices.iter().map(|i| i.id).collect();
    // The entries OAS billed on them that obop does not hold as billed (a full run links them).
    let billed = work
        .entries
        .iter()
        .filter(|e| !e.deleted && e.invoice.is_some_and(|i| ids.contains(&i)))
        .filter(|e| {
            cx.done("time_entry", &e.id.to_string())
                .is_none_or(|(id, _)| cx.text("time_billing", id, "invoice_id").is_empty())
        })
        .count();
    let mut note =
        "--only writes no time-billing links: tracked time is not linked to the invoices it imports"
            .to_string();
    if billed > 0 {
        let _ = write!(
            note,
            "; OAS billed {billed} time entr{} on them, which obop does not take as billed: do not bill that time again",
            if billed == 1 { "y" } else { "ies" }
        );
    }
    notes.push(note);
}

/// Without the invoices in the list, an imported invoice is not linked to the draft entry of its
/// sale. Say so, or the sale could be booked a second time.
fn unlinked_note(
    cx: &Ctx<'_>,
    oas: &Oas,
    work: &Work,
    dp: &drafts::Plan<'_>,
    notes: &mut Vec<String>,
) {
    let backend = cx.app.store.backend();
    let pending: HashSet<i64> = oas.drafts.iter().map(|d| d.id).collect();
    let live = |entry: &str| {
        matches!(
            cx.text("accounting_move", entry, "state").as_str(),
            "draft" | "posted"
        )
    };
    let labels: Vec<String> = work
        .invoices
        .iter()
        .filter(|i| i.issued)
        .filter(|i| {
            let Some(d) = i.ledger_draft.filter(|d| pending.contains(d)) else {
                return false;
            };
            let carried = dp.new.iter().any(|n| n.id == d)
                || cx
                    .done(drafts::TABLE, &d.to_string())
                    .is_some_and(|(entry, _)| live(entry));
            carried
                && cx
                    .done("invoice", &i.id.to_string())
                    .is_some_and(|(id, _)| {
                        backend.get("invoice_posting", id).ok().flatten().is_none()
                    })
        })
        .map(|i| i.label())
        .collect();
    if !labels.is_empty() {
        notes.push(format!(
            "imported invoice(s) not linked to the draft entry of their sale: run with --only invoices,drafts --post to link them, and do not book them in obop: {}",
            labels.join(", ")
        ));
    }
}

/// Whether the posted entries of obop add up to the trial balance of the file. This mode books
/// nothing, so a difference is a note, never a failure.
fn balance_note(cx: &Ctx<'_>, conn: &rusqlite::Connection) -> Result<String, String> {
    let want: BTreeMap<String, (i64, i64)> = source::trial_balance(conn)?
        .into_iter()
        .map(|(account, sums)| (account.to_string(), sums))
        .collect();
    let backend = cx.app.store.backend();
    let posted: HashSet<String> = backend
        .list("accounting_move")
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter(|(_, f)| {
            matches!(
                f.get("state").and_then(J::as_str),
                Some("posted" | "reversed")
            )
        })
        .map(|(id, _)| id)
        .collect();
    let code_of: HashMap<String, String> = existing(cx.app, "accounting_account", "code")
        .into_iter()
        .map(|(code, id)| (id, code))
        .collect();
    let mut got: BTreeMap<String, (i64, i64)> = BTreeMap::new();
    for (_, f) in backend
        .list("accounting_move_line")
        .map_err(|e| e.to_string())?
    {
        let text = |k: &str| f.get(k).and_then(J::as_str).unwrap_or_default();
        if !posted.contains(text("move_id")) {
            continue;
        }
        let code = code_of.get(text("account_id")).cloned().unwrap_or_default();
        let sums = got.entry(code).or_default();
        sums.0 += f.get("debit").and_then(J::as_i64).unwrap_or(0);
        sums.1 += f.get("credit").and_then(J::as_i64).unwrap_or(0);
    }
    let codes: BTreeSet<&String> = want.keys().chain(got.keys()).collect();
    let diffs: Vec<String> = codes
        .into_iter()
        .filter_map(|code| {
            let (w, g) = (
                want.get(code).copied().unwrap_or_default(),
                got.get(code).copied().unwrap_or_default(),
            );
            (w != g).then(|| format!("account {code}: OAS {w:?}, obop {g:?}"))
        })
        .collect();
    Ok(if diffs.is_empty() {
        let (debit, credit) = want
            .values()
            .fold((0i64, 0i64), |a, b| (a.0 + b.0, a.1 + b.1));
        format!(
            "the posted entries in obop add up to the trial balance of OAS: {} account(s), total debit {debit}, total credit {credit} (minor units)",
            want.len()
        )
    } else {
        format!(
            "the posted entries in obop do NOT add up to the trial balance of OAS: {} account(s) differ (debit, credit, minor units), first: {}. --only books nothing: entries made in obop, opening balances or vouchers that are not in obop explain a difference",
            diffs.len(),
            diffs.iter().take(5).cloned().collect::<Vec<_>>().join("; ")
        )
    })
}

/// The rows of the parties and the drafts, worked out before anything is written; the invoices
/// have theirs from `work_import`.
fn rows(
    cx: &Ctx<'_>,
    oas: &Oas,
    only: Only,
    dp: &drafts::Plan<'_>,
    parties: &Parties<'_>,
    rep: &mut Report,
) {
    if only.invoices() && !oas.customers.is_empty() {
        let mut r = Row {
            from: "customer".into(),
            to: "party".into(),
            new: parties.new.len(),
            matched: parties.matched.len(),
            already: parties.already,
            ..Row::default()
        };
        if parties.waiting > 0 {
            r.note = format!(
                "{} customer(s) of invoices that wait for --post",
                parties.waiting
            );
        }
        rep.rows.push(r);
    }
    if only.drafts() {
        rep.rows.extend(journal_row(cx, dp));
        rep.rows.extend(drafts::row(cx, oas, dp));
    }
}

/// The journal of the drafts, when it is made or used.
fn journal_row(cx: &Ctx<'_>, dp: &drafts::Plan<'_>) -> Option<Row> {
    let mut r = Row {
        from: "draft journal".into(),
        to: "accounting_journal".into(),
        ..Row::default()
    };
    if cx.done("journal", drafts::JOURNAL_KEY).is_some() {
        r.already = 1;
    } else if dp.new.is_empty() {
        return None;
    } else if existing(cx.app, "accounting_journal", "code").contains_key(drafts::JOURNAL_CODE) {
        r.matched = 1;
    } else {
        r.new = 1;
        r.note = format!("journal {}", drafts::JOURNAL_CODE);
    }
    Some(r)
}

fn write_parties(cx: &mut Ctx<'_>, parties: &Parties<'_>) -> Result<(), String> {
    for (c, party) in &parties.matched {
        cx.remember("customer", &c.id.to_string(), "party", party, "")?;
    }
    let new = parties
        .new
        .iter()
        .map(|c| crate::customer_item(c))
        .collect();
    cx.bulk("party", Some("customer"), new)?;
    Ok(())
}

/// The id of the journal of the drafts, made if it is missing.
fn draft_journal(cx: &mut Ctx<'_>) -> Result<String, String> {
    if let Some((id, _)) = cx.done("journal", drafts::JOURNAL_KEY) {
        return Ok(id.clone());
    }
    if let Some(id) = existing(cx.app, "accounting_journal", "code")
        .get(drafts::JOURNAL_CODE)
        .cloned()
    {
        cx.remember(
            "journal",
            drafts::JOURNAL_KEY,
            "accounting_journal",
            &id,
            "",
        )?;
        return Ok(id);
    }
    let made = cx.bulk(
        "accounting_journal",
        Some("journal"),
        vec![(
            drafts::JOURNAL_KEY.into(),
            String::new(),
            drafts::journal_fields(),
        )],
    )?;
    made.into_iter()
        .next()
        .ok_or_else(|| "the journal of the drafts was not created".into())
}

/// The entries of the new drafts, then the lines of every carried draft entry that has none.
fn write_drafts(cx: &mut Ctx<'_>, oas: &Oas, dp: &drafts::Plan<'_>) -> Result<(), String> {
    if !dp.new.is_empty() {
        let journal = draft_journal(cx)?;
        let moves = dp
            .new
            .iter()
            .map(|d| drafts::move_item(dp, d, &journal))
            .collect();
        cx.bulk("accounting_move", Some(drafts::TABLE), moves)?;
    }
    let lined = lined_moves(cx)?;
    let codes = existing(cx.app, "accounting_account", "code");
    let mut lines = vec![];
    for d in &oas.drafts {
        let Some((entry, _)) = cx.done(drafts::TABLE, &d.id.to_string()) else {
            continue;
        };
        if !unfinished(cx, &lined, entry) {
            continue;
        }
        let mut accounts = HashMap::new();
        for (account, ..) in &d.lines {
            let id = codes
                .get(&account.to_string())
                .ok_or_else(|| format!("obop has no account with code {account}"))?;
            accounts.insert(*account, id.clone());
        }
        lines.extend(move_lines(entry, &d.description, &d.lines, &accounts));
    }
    cx.bulk("accounting_move_line", None, lines)?;
    Ok(())
}
