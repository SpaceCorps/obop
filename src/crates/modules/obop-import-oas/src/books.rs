//! Which voucher of OAS is an invoice's sale, what obop holds of a voucher, and what obop has
//! booked against an entry. The links the importer makes or moves, and what it writes about them,
//! are decided here, so that one note does not say the opposite of another.

use crate::source::{self, Voucher};
use crate::work::Invoice;
use crate::{Ctx, Oas, drafts, existing, work_import};
use serde_json::Value as J;
use std::collections::{HashMap, HashSet};

/// The voucher OAS booked an invoice's sale by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sale {
    /// No voucher of the file can be it.
    None,
    One(i64),
    /// Several could be, and the importer picks none of them.
    Several,
}

impl Sale {
    pub(crate) fn one(self) -> Option<i64> {
        match self {
            Self::One(v) => Some(v),
            _ => None,
        }
    }
}

/// The vouchers with the text, date and amount OAS gave the invoice. The approved draft leaves no
/// link in OAS.
fn by_text(oas: &Oas, i: &Invoice, customer: &str) -> Vec<i64> {
    let kind = if i.credits.is_some() {
        "Kreditfaktura"
    } else {
        "Faktura"
    };
    let name = i.printed("name").unwrap_or_else(|| customer.to_string());
    let want = format!("{kind} {} {name}", i.label());
    let Some(gross) = i
        .net()
        .ok()
        .zip(i.vat().ok())
        .and_then(|(net, vat)| net.checked_add(vat))
        .map(i64::abs)
    else {
        return vec![];
    };
    oas.vouchers
        .iter()
        .filter(|v| {
            v.description == want
                && v.event_date == i.issue_date
                && v.lines.iter().map(|l| l.1).sum::<i64>() == gross
        })
        .map(|v| v.id)
        .collect()
}

/// The carried drafts that left the file with one content, and the vouchers with that content.
/// Which draft became which voucher cannot be told when there are more such drafts than vouchers.
pub(crate) struct Alike<'a> {
    /// (OAS draft id, entry) of those that can have been approved: the ones whose entry is still a
    /// draft or a posted one, or all of them when none is (their entries were cancelled).
    pub drafts: Vec<(i64, &'a str)>,
    /// The vouchers that no carried draft became in an earlier run.
    pub vouchers: Vec<&'a Voucher>,
}

impl Alike<'_> {
    /// Whether which of them was approved cannot be told.
    pub(crate) fn unsure(&self) -> bool {
        !self.vouchers.is_empty() && self.drafts.len() > self.vouchers.len()
    }
}

/// The drafts and vouchers of the content `hash` ([`Alike`]).
pub(crate) fn alike<'a>(cx: &'a Ctx<'_>, oas: &'a Oas, hash: &str) -> Alike<'a> {
    let pending: HashSet<i64> = oas.drafts.iter().map(|d| d.id).collect();
    let became: HashSet<&str> = cx
        .ledger
        .iter()
        .filter(|((table, _), _)| table == "voucher")
        .map(|(_, (entry, _))| entry.as_str())
        .collect();
    let carried: HashSet<&str> = cx
        .ledger
        .iter()
        .filter(|((table, _), _)| table == drafts::TABLE)
        .map(|(_, (entry, _))| entry.as_str())
        .collect();
    let mut all: Vec<(i64, &str)> = cx
        .ledger
        .iter()
        .filter(|((table, _), (entry, h))| {
            table == drafts::TABLE && h == hash && !became.contains(entry.as_str())
        })
        .filter_map(|((_, id), (entry, _))| Some((id.parse().ok()?, entry.as_str())))
        .filter(|(id, _)| !pending.contains(id))
        .collect();
    all.sort_unstable();
    let open: Vec<_> = all
        .iter()
        .copied()
        .filter(|(_, e)| {
            matches!(
                cx.text("accounting_move", e, "state").as_str(),
                "draft" | "posted"
            )
        })
        .collect();
    let vouchers = oas
        .vouchers
        .iter()
        .filter(|v| {
            source::content_hash(&v.event_date, &v.description, &v.counterparty, &v.lines) == hash
                && !cx
                    .done("voucher", &v.id.to_string())
                    .is_some_and(|(e, _)| carried.contains(e.as_str()))
        })
        .collect();
    Alike {
        drafts: if open.is_empty() { all } else { open },
        vouchers,
    }
}

/// The vouchers the invoice's carried ledger draft can have become: it left the file, and they have
/// its content, which an approval copies. `None` when which of the drafts with that content was
/// approved cannot be told.
fn by_draft(cx: &Ctx<'_>, oas: &Oas, i: &Invoice) -> Option<Vec<i64>> {
    let Some(draft) = i.ledger_draft else {
        return Some(vec![]);
    };
    if oas.drafts.iter().any(|d| d.id == draft) {
        return Some(vec![]);
    }
    let Some((entry, hash)) = cx.done(drafts::TABLE, &draft.to_string()) else {
        return Some(vec![]);
    };
    // An earlier full run made the draft's entry its voucher.
    if let Some(v) = oas.vouchers.iter().find(|v| {
        cx.done("voucher", &v.id.to_string())
            .is_some_and(|(e, _)| e == entry)
    }) {
        return Some(vec![v.id]);
    }
    let same = alike(cx, oas, hash);
    // Its entry was cancelled while another of that content stands: OAS rejected this one.
    if same.vouchers.is_empty() || !same.drafts.iter().any(|(id, _)| *id == draft) {
        return Some(vec![]);
    }
    (!same.unsure()).then(|| same.vouchers.iter().map(|v| v.id).collect())
}

/// The voucher of the sale: the one with OAS's own text, else the one the carried ledger draft
/// became.
pub(crate) fn sale(cx: &Ctx<'_>, oas: &Oas, i: &Invoice, customer: &str) -> Sale {
    let mut found = by_text(oas, i, customer);
    if found.is_empty() {
        match by_draft(cx, oas, i) {
            Some(vouchers) => found = vouchers,
            None => return Sale::Several,
        }
    }
    match found[..] {
        [] => Sale::None,
        [one] => Sale::One(one),
        _ => Sale::Several,
    }
}

/// What obop holds of a voucher.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Held {
    /// Exactly one entry that stands is that voucher.
    Entry(String),
    /// No entry of its series has its number.
    Missing,
    /// Entries with its number that are not that voucher or book nothing, or more than one that is.
    Unclear,
}

/// The entries of obop by journal and reference, with their lines.
pub(crate) struct Books {
    journals: HashMap<String, String>,
    entries: HashMap<(String, String), Vec<(String, String)>>,
    sums: HashMap<String, drafts::Sums>,
}

impl Books {
    pub(crate) fn read(cx: &Ctx<'_>) -> Result<Self, String> {
        let mut entries: HashMap<(String, String), Vec<(String, String)>> = HashMap::new();
        for (id, f) in cx
            .app
            .store
            .backend()
            .list("accounting_move")
            .map_err(|e| e.to_string())?
        {
            let text = |k: &str| f.get(k).and_then(J::as_str).unwrap_or_default().to_string();
            entries
                .entry((text("journal_id"), text("reference")))
                .or_default()
                .push((id, text("date")));
        }
        Ok(Self {
            journals: existing(cx.app, "accounting_journal", "code"),
            entries,
            sums: drafts::entry_sums(cx)?,
        })
    }

    /// The voucher's entry as `sie import` of the books makes it: in the journal of the series,
    /// with the voucher's number, date and lines.
    pub(crate) fn of(&self, cx: &Ctx<'_>, v: &Voucher) -> Held {
        let journal = cx
            .done("journal", &v.series)
            .map(|x| x.0.clone())
            .or_else(|| self.journals.get(&v.series).cloned());
        let Some(named) = journal.and_then(|j| self.entries.get(&(j, v.reference()))) else {
            return Held::Missing;
        };
        let want = drafts::Sums::of_file(&v.lines);
        let mut fit = named.iter().filter(|(id, date)| {
            *date == v.event_date && self.sums.get(id) == Some(&want) && work_import::stands(cx, id)
        });
        match (fit.next(), fit.next()) {
            (Some((id, _)), None) => Held::Entry(id.clone()),
            _ => Held::Unclear,
        }
    }
}

/// The invoice records the import made.
fn imported_invoices<'a>(cx: &'a Ctx<'_>) -> HashSet<&'a str> {
    cx.ledger
        .iter()
        .filter(|((table, _), _)| table == "invoice")
        .map(|(_, (id, _))| id.as_str())
        .collect()
}

/// The entries that stand of the credits made in obop (not imported from the file) of the invoice
/// record `invoice`.
pub(crate) fn own_credit_entries(cx: &Ctx<'_>, invoice: &str) -> Result<Vec<String>, String> {
    let imported = imported_invoices(cx);
    Ok(cx
        .app
        .store
        .backend()
        .find("invoice_credit", "original_id", &J::from(invoice))
        .map_err(|e| format!("cannot read invoice_credit: {e}"))?
        .into_iter()
        .filter(|(_, f)| {
            !f.get("credit_invoice_id")
                .and_then(J::as_str)
                .is_some_and(|note| imported.contains(note))
        })
        .filter_map(|(_, f)| Some(f.get("move_id")?.as_str()?.to_string()))
        .filter(|entry| !entry.is_empty() && work_import::stands(cx, entry))
        .collect())
}

/// Whether something of the user's is booked against the entry: a bank transaction settles or is
/// matched to one of its items (a match that was undone does not count), or an entry that stands (a
/// payment, or a credit made in obop) settles one. The import's own marks do not count (between the drafts it carries, and of the
/// credit notes it imported), nor does a credit made in obop of the invoice record `invoice`, which
/// moves with that invoice's link.
pub(crate) fn hangs_on(cx: &Ctx<'_>, entry: &str, invoice: Option<&str>) -> Result<bool, String> {
    let backend = cx.app.store.backend();
    let mut own: HashSet<String> = cx
        .ledger
        .iter()
        .filter(|((table, _), _)| table == drafts::TABLE)
        .map(|(_, (entry, _))| entry.clone())
        .collect();
    let imported = imported_invoices(cx);
    for (_, link) in backend
        .list("invoice_credit")
        .map_err(|e| format!("cannot read invoice_credit: {e}"))?
    {
        let text = |k: &str| link.get(k).and_then(J::as_str).unwrap_or_default();
        if imported.contains(text("credit_invoice_id")) {
            own.insert(text("move_id").to_string());
        }
    }
    if let Some(invoice) = invoice {
        own.extend(own_credit_entries(cx, invoice)?);
    }
    let find = |model: &str, field: &str, value: &str| {
        backend
            .find(model, field, &J::from(value))
            .map_err(|e| format!("cannot read {model}: {e}"))
    };
    for (line, _) in find("accounting_move_line", "move_id", entry)? {
        if !find("accounting_bank_statement_line", "settles_line_id", &line)?.is_empty() {
            return Ok(true);
        }
        // Undoing a match keeps the line it was matched to.
        if find("accounting_bank_statement_line", "move_line_id", &line)?
            .iter()
            .any(|(_, l)| l.get("state").and_then(J::as_str) != Some("unmatched"))
        {
            return Ok(true);
        }
        for (_, other) in find("accounting_move_line", "settles_line_id", &line)? {
            let by = other.get("move_id").and_then(J::as_str).unwrap_or_default();
            if !own.contains(by) && work_import::stands(cx, by) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// What happens to the link of an imported invoice.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Link {
    /// It stays where it is.
    Keep,
    /// It goes to the new entry.
    Move,
    /// It stays on the unposted draft of the sale, because something is booked against that draft.
    Tied,
}

/// The link of invoice `i` is on entry `old` and its entry in the books is `new`. A link moves off
/// an entry that books nothing, and off the unposted carried draft of the invoice's own sale once
/// the books hold the voucher.
pub(crate) fn link_change(
    cx: &Ctx<'_>,
    i: &Invoice,
    old: &str,
    new: &str,
    new_is_voucher: bool,
) -> Result<Link, String> {
    if old == new {
        return Ok(Link::Keep);
    }
    if !work_import::stands(cx, old) {
        return Ok(Link::Move);
    }
    if !(new_is_voucher && work_import::unposted_draft_of(cx, i, old)) {
        return Ok(Link::Keep);
    }
    let record = cx.done("invoice", &i.id.to_string()).map(|x| x.0.clone());
    Ok(if hangs_on(cx, old, record.as_deref())? {
        Link::Tied
    } else {
        Link::Move
    })
}
