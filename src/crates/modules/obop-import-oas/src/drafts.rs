//! Ledger drafts OAS has not approved. They are not books. With `--drafts` they are carried as
//! draft entries in a journal of their own, which the importer never posts. When OAS approves one
//! later, its voucher takes over the entry, so that nothing is booked twice. That part, and the
//! checks, also run without `--drafts` for what an earlier run carried.

use crate::books::{self, Books, Held};
use crate::source::{self, Draft, Line, Voucher};
use crate::work::{Invoice, Work};
use crate::{Ctx, Oas, Options, Row, existing, work_import};
use serde_json::{Value as J, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;

/// The OAS table, and the source table of a carried draft in the import map.
pub(crate) const TABLE: &str = "draft";
/// The source id of the drafts' journal in the import map (no voucher series is named so).
pub(crate) const JOURNAL_KEY: &str = TABLE;
pub(crate) const JOURNAL_CODE: &str = "OASDRAFT";
pub(crate) const JOURNAL_NAME: &str = "OAS unapproved drafts";
const REFERENCE: &str = "OAS-DRAFT-";
/// Said wherever the report asks to take an entry out of the books.
pub(crate) const FIRST: &str = " (after taking back anything booked against it)";

pub(crate) fn reference(id: i64) -> String {
    format!("{REFERENCE}{id}")
}

/// Whether an entry still has the reference the importer gave it as a draft.
pub(crate) fn is_reference(text: &str) -> bool {
    text.starts_with(REFERENCE)
}

/// The journal the drafts are carried into, when it has to be made.
pub(crate) fn journal_fields() -> J {
    json!({"name": JOURNAL_NAME, "code": JOURNAL_CODE, "kind": "general", "currency": crate::LEDGER_CURRENCY, "active": true})
}

/// The entry of one new draft in journal `journal`, as a row of `bulk_create`.
pub(crate) fn move_item(pl: &Plan<'_>, d: &Draft, journal: &str) -> (String, String, J) {
    (
        d.id.to_string(),
        d.hash.clone(),
        json!({"journal_id": journal, "date": d.event_date,
               "reference": reference(d.id), "narration": pl.narration(d)}),
    )
}

/// What a run does about drafts.
#[derive(Default)]
pub(crate) struct Plan<'a> {
    /// The drafts this run carries over (`--drafts` only).
    pub new: Vec<&'a Draft>,
    /// Voucher id -> the entry of the carried draft that OAS has approved as that voucher.
    pub adopt: BTreeMap<i64, String>,
    /// Draft id -> the number of the invoice its credit note reverses although nothing booked it.
    unbooked: BTreeMap<i64, String>,
    /// Draft id -> what to say when the sale it books is booked in obop by another entry.
    twice: BTreeMap<i64, String>,
}

impl Plan<'_> {
    pub fn narration(&self, d: &Draft) -> String {
        let mut s = format!(
            "UNAPPROVED OAS DRAFT, not in the OAS ledger\n{}",
            d.description
        );
        if !d.counterparty.is_empty() {
            let _ = write!(s, "\nCounterparty: {}", d.counterparty);
        }
        let _ = write!(
            s,
            "\nOAS draft {}, proposed by {} at {}",
            d.id, d.created_by, d.created_at
        );
        if let Some(original) = self.unbooked.get(&d.id) {
            let _ = write!(s, "\nWARNING: {}", unbooked_warning(original));
        }
        if let Some(warning) = self.twice.get(&d.id) {
            let _ = write!(s, "\nWARNING: {warning}");
        }
        s
    }
}

fn unbooked_warning(original: &str) -> String {
    format!(
        "it credits {original}, which was never booked (no voucher and no pending draft); posting this alone would leave negative revenue"
    )
}

/// The lines of one entry: (debit, credit) by account code, and how many lines.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Sums(BTreeMap<String, (i64, i64)>, usize);

impl Sums {
    fn add(&mut self, account: String, debit: i64, credit: i64) {
        let e = self.0.entry(account).or_default();
        e.0 += debit;
        e.1 += credit;
        self.1 += 1;
    }

    pub(crate) fn of_file(lines: &[Line]) -> Self {
        let mut s = Self::default();
        for (account, debit, credit, _) in lines {
            s.add(account.to_string(), *debit, *credit);
        }
        s
    }
}

/// What obop holds, by entry.
pub(crate) fn entry_sums(cx: &Ctx<'_>) -> Result<HashMap<String, Sums>, String> {
    let backend = cx.app.store.backend();
    let code_of: HashMap<String, String> = existing(cx.app, "accounting_account", "code")
        .into_iter()
        .map(|(code, id)| (id, code))
        .collect();
    let mut out: HashMap<String, Sums> = HashMap::new();
    for (_, f) in backend
        .list("accounting_move_line")
        .map_err(|e| e.to_string())?
    {
        let text = |k: &str| f.get(k).and_then(J::as_str).unwrap_or_default();
        let amount = |k: &str| f.get(k).and_then(J::as_i64).unwrap_or(0);
        let account = code_of.get(text("account_id")).cloned().unwrap_or_default();
        out.entry(text("move_id").to_string()).or_default().add(
            account,
            amount("debit"),
            amount("credit"),
        );
    }
    Ok(out)
}

fn state(cx: &Ctx<'_>, entry: &str) -> String {
    cx.text("accounting_move", entry, "state")
}

/// What to do about a carried draft that OAS has approved, in a run that writes no voucher.
/// `invoice`: the draft is the sale of an invoice, and whether its voucher is this one, so that the
/// invoice's link follows it (`--only invoices,drafts --post` moves it).
fn approved_elsewhere(
    cx: &Ctx<'_>,
    v: &Voucher,
    draft: i64,
    entry: &str,
    books: &Books,
    invoice: Option<bool>,
) -> String {
    let (name, voucher) = (reference(draft), v.reference());
    let posted = state(cx, entry) == "posted";
    let advice = if cx.ledger.keys().any(|(table, _)| table == "voucher") {
        format!("run once without --only, which gives the entry {name} to the voucher")
    } else {
        match books.of(cx, v) {
            Held::Entry(_) if posted => format!(
                "the entry {name} and the voucher {voucher} are both in the books: reverse one of the two, keeping the one an invoice is linked to{FIRST}"
            ),
            Held::Entry(_) => match invoice {
                Some(false) => format!(
                    "obop has voucher {voucher} already: do not post the entry {name}; its invoice is not matched to that voucher, so leave the entry while the invoice is linked to it"
                ),
                Some(true) => format!(
                    "obop has voucher {voucher} already: cancel the entry {name}{FIRST} once its invoice is on the voucher (--only invoices,drafts --post moves it), posting it would book it twice"
                ),
                None => format!(
                    "obop has voucher {voucher} already: cancel the entry {name}{FIRST}, posting it would book it twice"
                ),
            },
            Held::Unclear => {
                let next = if posted {
                    format!(
                        "the entry {name} is posted: if one of them books the sale too, reverse one of the two{FIRST}"
                    )
                } else {
                    format!("neither post nor cancel the entry {name} before that")
                };
                format!(
                    "obop's entry {voucher} is not that voucher (another date or other lines, more than one, or it books nothing): check the books; {next}"
                )
            }
            Held::Missing if posted => format!(
                "the entry {name} is posted and stands for it: do not import voucher {voucher} on top of it"
            ),
            Held::Missing => match invoice {
                Some(true) => format!(
                    "obop has no voucher {voucher}: import it with the books, run this import again with --only invoices,drafts --post, then cancel the entry {name}{FIRST}"
                ),
                Some(false) => format!(
                    "obop has no voucher {voucher}: import it with the books; its invoice is not matched to that voucher, so do not post the entry {name}, and leave it while the invoice is linked to it"
                ),
                None => format!(
                    "obop has no voucher {voucher}: import it with the books, then cancel the entry {name}{FIRST}"
                ),
            },
        }
    };
    format!("OAS draft {draft} was approved in OAS as voucher {voucher}; {advice}")
}

/// The issued invoice of the file whose ledger draft is `draft`.
fn of_draft(work: &Work, draft: i64) -> Option<&Invoice> {
    work.invoices
        .iter()
        .find(|i| i.issued && i.ledger_draft == Some(draft))
}

/// `(OAS draft id, entry, content hash)` of every carried draft, by id.
fn carried(cx: &Ctx<'_>) -> Vec<(i64, String, String)> {
    let mut out: Vec<_> = cx
        .ledger
        .iter()
        .filter(|((table, _), _)| table == TABLE)
        .filter_map(|((_, id), (entry, hash))| {
            Some((id.parse().ok()?, entry.clone(), hash.clone()))
        })
        .collect();
    out.sort();
    out
}

/// Sort out the drafts before anything is written. `taken` are the `(journal, reference)` pairs of
/// the entries obop has.
pub(crate) fn plan<'a>(
    cx: &Ctx<'_>,
    oas: &'a Oas,
    work: &Work,
    opts: &Options,
    taken: &HashSet<(String, String)>,
    problems: &mut Vec<String>,
    notes: &mut Vec<String>,
) -> Plan<'a> {
    let mut out = Plan::default();
    let in_file: HashMap<i64, &Draft> = oas.drafts.iter().map(|d| (d.id, d)).collect();
    let carried = carried(cx);
    // Contents of drafts that left the file whose approval cannot be told apart: neither is taken
    // over, and one note says what to do.
    let unsure: BTreeMap<&str, books::Alike<'_>> = carried
        .iter()
        .filter(|(id, ..)| !in_file.contains_key(id))
        .map(|(_, _, hash)| (hash.as_str(), books::alike(cx, oas, hash)))
        .filter(|(_, a)| {
            a.unsure() && matches!(state(cx, a.drafts[0].1).as_str(), "draft" | "posted")
        })
        .collect();
    let told: HashSet<&str> = unsure
        .values()
        .flat_map(|a| a.drafts.iter().map(|(_, entry)| *entry))
        .collect();
    for a in unsure.values() {
        let ids: Vec<String> = a.drafts.iter().map(|(id, _)| id.to_string()).collect();
        let vouchers: Vec<String> = a.vouchers.iter().map(|v| v.reference()).collect();
        notes.push(format!(
            "OAS drafts {} are no longer in the file and have the content of the voucher(s) {}, so obop cannot tell which of them was approved: check in OAS, cancel the entry of each rejected one{FIRST} (reverse it if it is posted), and run the import again",
            ids.join(" and "),
            vouchers.join(" and ")
        ));
    }
    // The entries that are a voucher already, or become one in this run.
    let mut vouched: HashSet<String> = cx
        .ledger
        .iter()
        .filter(|((table, _), _)| table == "voucher")
        .map(|(_, (entry, _))| entry.clone())
        .collect();
    if !carried.is_empty() {
        let read = entry_sums(cx).and_then(|sums| {
            // Only a run that writes no voucher asks what obop holds of one.
            let books = opts.only.map(|_| Books::read(cx)).transpose()?;
            Ok((sums, books))
        });
        let (entries, books) = match read {
            Ok(x) => x,
            Err(e) => {
                problems.push(e);
                return out;
            }
        };
        let customers: HashMap<i64, &str> = oas
            .customers
            .iter()
            .map(|c| (c.id, c.name.as_str()))
            .collect();
        for v in &oas.vouchers {
            if cx.done("voucher", &v.id.to_string()).is_some() {
                continue;
            }
            let hash =
                source::content_hash(&v.event_date, &v.description, &v.counterparty, &v.lines);
            if unsure.contains_key(hash.as_str()) {
                continue;
            }
            // Only a draft that left the file can have been approved.
            let Some((id, entry, _)) = carried.iter().find(|(id, entry, h)| {
                *h == hash
                    && !in_file.contains_key(id)
                    && !vouched.contains(entry)
                    && matches!(state(cx, entry).as_str(), "draft" | "posted")
            }) else {
                continue;
            };
            // `--only` writes no voucher, so it takes nothing over.
            if let Some(books) = &books {
                let sale = of_draft(work, *id);
                let invoice = sale.map(|i| {
                    let name = customers.get(&i.customer).copied().unwrap_or_default();
                    books::sale(cx, oas, i, name).one() == Some(v.id)
                });
                notes.push(approved_elsewhere(cx, v, *id, entry, books, invoice));
                vouched.insert(entry.clone());
                continue;
            }
            if entries
                .get(entry)
                .is_some_and(|s| *s != Sums::of_file(&v.lines))
            {
                problems.push(format!(
                    "{} is the approval of the carried draft {}, but the lines of that entry were changed in obop: restore them, or cancel the entry (if it is posted, reverse it and post the opposite entry), and run again",
                    v.reference(),
                    reference(*id)
                ));
            }
            if state(cx, entry) == "posted" {
                notes.push(format!(
                    "{} is the approval of the carried draft {}, whose entry is posted in obop already: it stays as it is, with that reference",
                    v.reference(),
                    reference(*id)
                ));
            }
            out.adopt.insert(v.id, entry.clone());
            vouched.insert(entry.clone());
        }
    }
    for (id, entry, hash) in &carried {
        if let Some(d) = in_file.get(id) {
            if *hash != d.hash {
                notes.push(format!(
                    "OAS draft {id} changed after it was carried over; the entry {} keeps the old values",
                    reference(*id)
                ));
            }
        } else if !vouched.contains(entry) && !told.contains(entry.as_str()) {
            let approved = oas.vouchers.iter().find(|v| {
                source::content_hash(&v.event_date, &v.description, &v.counterparty, &v.lines)
                    == *hash
            });
            match state(cx, entry).as_str() {
                "draft" => {
                    let gone = match approved {
                        Some(v) => format!(
                            "OAS draft {id} has the content of voucher {} (approved in OAS?)",
                            v.reference()
                        ),
                        None => format!(
                            "OAS draft {id} is no longer in the file and no voucher has its content (rejected in OAS?)"
                        ),
                    };
                    notes.push(format!(
                        "{gone}: cancel the entry {} yourself{FIRST}; the importer neither cancels nor deletes it",
                        reference(*id)
                    ));
                }
                "posted" => notes.push(match approved {
                    None => format!(
                        "the entry {} is posted in obop, but the file has neither OAS draft {id} nor a voucher with its content: reverse it{FIRST} if OAS rejected it",
                        reference(*id)
                    ),
                    Some(v) => format!(
                        "the entry {} is posted in obop, and voucher {} has its content: if both are in the books, reverse one of the two{FIRST}",
                        reference(*id),
                        v.reference()
                    ),
                }),
                "reversed" if work_import::stands(cx, entry) => notes.push(format!(
                    "WARNING: the entry {} was reversed, but its opposite entry is not posted, so it still stands in the books: post the opposite entry (if OAS approved the draft as a voucher, it is booked twice until then), then run again with --post",
                    reference(*id)
                )),
                _ => {}
            }
        }
    }
    if opts.drafts {
        out.new = oas
            .drafts
            .iter()
            .filter(|d| cx.done(TABLE, &d.id.to_string()).is_none())
            .collect();
    }
    let known: HashSet<i64> = oas.accounts.iter().map(|a| a.number).collect();
    let journal = cx
        .done("journal", JOURNAL_KEY)
        .map(|x| x.0.clone())
        .or_else(|| {
            existing(cx.app, "accounting_journal", "code")
                .get(JOURNAL_CODE)
                .cloned()
        });
    for d in &out.new {
        if let Some(j) = &journal
            && taken.contains(&(j.clone(), reference(d.id)))
        {
            problems.push(format!(
                "a move with reference {} already exists in journal {JOURNAL_CODE} but is not in the import map (an interrupted run or a hand entry): delete or rename it, then run again",
                reference(d.id)
            ));
        }
    }
    let credits = work_import::unbooked_credits(cx, oas, work);
    let elsewhere = work_import::booked_elsewhere(cx, oas, work);
    for d in &oas.drafts {
        let is_new = out.new.iter().any(|n| n.id == d.id);
        let entry = cx.done(TABLE, &d.id.to_string()).map(|x| x.0.clone());
        if !is_new && entry.is_none() {
            continue;
        }
        // An entry that books nothing any more cannot book the sale a second time.
        let live = entry.is_none_or(|e| work_import::stands(cx, &e));
        if live
            && let Some(sale) = work
                .invoices
                .iter()
                .filter(|i| i.ledger_draft == Some(d.id))
                .find_map(|i| elsewhere.get(&i.id))
        {
            let warning = format!("{}; do not post both", sale.describe());
            notes.push(format!(
                "WARNING: OAS draft {} ({}): {warning}",
                d.id, d.description
            ));
            out.twice.insert(d.id, warning);
        }
        for (account, ..) in &d.lines {
            if !known.contains(account) {
                problems.push(format!(
                    "OAS draft {}: account {account} is not in the account table",
                    d.id
                ));
            }
        }
        if let Some(original) = credits.get(&d.id) {
            notes.push(format!(
                "WARNING: OAS draft {} ({}): {}",
                d.id,
                d.description,
                unbooked_warning(original)
            ));
            out.unbooked.insert(d.id, original.clone());
        }
    }
    if !out.new.is_empty() {
        notes.push(format!(
            "{} unapproved OAS draft(s) become draft entries in journal {JOURNAL_CODE}, never posted by the importer (not even with --post): they are not books until they are approved",
            out.new.len()
        ));
    }
    out
}

/// The report row, computed before the run writes anything.
pub(crate) fn row(cx: &Ctx<'_>, oas: &Oas, pl: &Plan<'_>) -> Option<Row> {
    let already = oas
        .drafts
        .iter()
        .filter(|d| cx.done(TABLE, &d.id.to_string()).is_some())
        .count();
    if pl.new.is_empty() && already == 0 {
        return None;
    }
    Some(Row {
        from: "draft+draft_line".into(),
        to: "accounting_move(+_line)".into(),
        new: pl.new.len(),
        already,
        note: format!(
            "{} line(s); unapproved, journal {JOURNAL_CODE}, never posted",
            pl.new.iter().map(|d| d.lines.len()).sum::<usize>()
        ),
        ..Row::default()
    })
}

/// Compare the carried drafts with the file. An entry somebody posted, cancelled or edited in obop
/// is a note (none of it is books, and an approval in OAS is checked before it takes over). An
/// entry this run made with other amounts, or a draft without an entry under `--drafts`, fails the
/// run.
pub(crate) fn verify(
    cx: &Ctx<'_>,
    oas: &Oas,
    pl: &Plan<'_>,
    opts: &Options,
    notes: &mut Vec<String>,
) -> Result<Option<String>, String> {
    if oas.drafts.is_empty() {
        return Ok(None);
    }
    let entries = entry_sums(cx)?;
    let none = Sums::default();
    let mut diffs = vec![];
    let mut kept = 0;
    for d in &oas.drafts {
        let Some((entry, hash)) = cx.done(TABLE, &d.id.to_string()) else {
            if opts.drafts {
                diffs.push(format!("OAS draft {} has no entry", d.id));
            }
            continue;
        };
        let state = state(cx, entry);
        if state != "draft" {
            notes.push(format!(
                "OAS draft {} is not approved in OAS, but its entry {} is {state} in obop",
                d.id,
                reference(d.id)
            ));
            continue;
        }
        kept += 1;
        let got = entries.get(entry).unwrap_or(&none);
        if *hash != d.hash || *got == Sums::of_file(&d.lines) {
            continue;
        }
        if pl.new.iter().any(|n| n.id == d.id) {
            diffs.push(format!(
                "OAS draft {}: the entry {} has other lines",
                d.id,
                reference(d.id)
            ));
        } else {
            notes.push(format!(
                "the entry {} has other lines than OAS draft {} (changed in obop?): it keeps them; if OAS approves the draft, {} until the lines are the same or the entry is cancelled",
                reference(d.id),
                d.id,
                if opts.only.is_some() {
                    "a run without --only stops"
                } else {
                    "the run stops"
                }
            ));
        }
    }
    if !diffs.is_empty() {
        return Err(format!(
            "DRAFT ENTRIES DIFFER from OAS ({} difference(s)); first: {}",
            diffs.len(),
            diffs.iter().take(5).cloned().collect::<Vec<_>>().join("; ")
        ));
    }
    Ok((kept > 0).then(|| format!("{kept} unapproved draft(s) kept as draft entries, NOT books")))
}
