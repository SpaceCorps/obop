//! The typed command `vat_computation.compute` (fill an `accounting_se_vat_report` from the
//! posted ledger, docs/spec/accounting-se.md section 3.2) and the rules that keep a return true.
//!
//! An X1 package cannot join models, so the sums are made here. Everything is driven by rows the
//! user created in `accounting_se_vat_code` and `accounting_se_vat_box`; no code, box, rate or
//! account is built in (BAS is not redistributed, D34) and none of it is checked against
//! Skatteverket. The report stays in state `draft`, `boxes_confirmed` is cleared, and nothing is
//! approved or filed from here.
//!
//! How a ledger line finds its box (the package has no `vat_code` field on a line, so the
//! existing `tax_id` of the line is the link, and the code's own `tax_id` names the tax):
//! - a line on the code's `vat_account_id` that carries its tax counts toward `vat_box_id`, on
//!   `vat_side`;
//! - a line with the tax on another VAT account (a VAT account of a code, or the account of a tax
//!   on the balance sheet) is VAT too: it counts in the code's own VAT box, and for a reverse
//!   charge in the box of the code whose VAT account it is, which must be an input box;
//! - any other line with the tax is a base line: it counts toward `base_box_id`, on `base_side`;
//! - a line on a VAT account with no `tax_id` is given to the one code that has that account and
//!   whose tax appears on another line of the same move.
//!
//! What cannot be placed refuses the whole computation and names the vouchers: an untaxed line on
//! a VAT account with no single code, a tax with no VAT code (a code without a box says the tax
//! is not reported), an entry in a journal of another currency (nothing is converted), a line
//! that would count the input VAT of a reverse charge as its base.
//!
//! The amount of a side is `credit - debit` for `credit` and `debit - credit` for `debit`. Moves
//! in state `posted` or `reversed` dated inside the period count (as in the SIE export); drafts
//! and cancelled moves do not. The report keeps minor units (ore); the boxes of the return, and
//! the answer of the command, are whole kronor, the ore dropped (SFF 2011:1261 22 kap. 1 §).
//!
//! A report is proposed and approved only for days that are a calendar month, a calendar quarter
//! or whole months of a year, only when its approved and filed neighbours cover the same days
//! (a correction) or none of them, and, when it was computed, only with the figures the ledger
//! gives now. An entry with a tax is not posted into days an approved or filed return covers
//! unless a new report of the same days is being made.

use crate::invoice_posting::foreign;
use crate::sie::{Env, from_iso};
use crate::vat_text as words;
use obop_commands::{Actor, Dispatcher, Principal, Store, Value};
use obop_registry::{CommandDef, DEFAULT_LONGTEXT_MAX, FieldDef, FieldKind, ModelDef, Module};
use obop_sie::Date;
use obop_storage::{Fields, Op};
use obop_types::DataClass;
use serde_json::{Value as J, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Weak};

const MODEL: &str = "vat_computation";
const GROUP: &str = "accounting.user";
const REPORT: &str = "accounting_se_vat_report";
const LINE: &str = "accounting_se_vat_report_line";
const BOX_MODEL: &str = "accounting_se_vat_box";
/// The vouchers named in one refusal or note.
const NAMED: usize = 10;

pub fn module() -> Module {
    let f = |name, description| FieldDef::new(name, description, DataClass::None, false, GROUP);
    Module {
        id: "se_vat".into(),
        name: "Swedish VAT report".into(),
        description: "Fills a Swedish VAT report from the posted ledger by the codes and boxes the user created".into(),
        models: vec![ModelDef {
            name: MODEL,
            description: "`compute` sums the posted moves of the period of a draft `accounting_se_vat_report` by the user's VAT codes and boxes and replaces the report's lines. Needs the accounting and accounting_se packages. UNVERIFIED: nothing is checked against Skatteverket; the report stays a draft",
            read_group: GROUP,
            write_group: GROUP,
            access: None,
            fields: vec![
                f("report", "Input: the id or the name (for example 2026-Q3) of the VAT report"),
                f("dry_run", "Input: only compute and show the lines, write nothing").kind(FieldKind::Bool),
                f("ok", "Answer: whether the report was computed").kind(FieldKind::Bool),
                f("written", "Answer: whether the lines of the report were replaced").kind(FieldKind::Bool),
                f("period", "Answer: the period summed, from and to"),
                f("moves", "Answer: how many posted moves of the period were read").kind(FieldKind::Number),
                f("lines", "Answer: the lines, one per box: box, kind, amount (ore, in whole kronor as on the return) and vouchers"),
                f("output_vat", "Answer: the sum of the output boxes in ore, in whole kronor").kind(FieldKind::Number),
                f("input_vat", "Answer: the sum of the input boxes in ore, in whole kronor").kind(FieldKind::Number),
                f("vat_to_pay", "Answer: output minus input in ore, from the whole boxes (box 49)").kind(FieldKind::Number),
                f("notes", "Answer: remarks (a list)"),
            ],
            commands: vec![CommandDef::new(
                "compute",
                "Compute a draft VAT report (give report, an id or a name) from the posted moves of its period by the VAT codes and boxes you created. Replaces the lines of that report; refused when it is not a draft, when its days are no period, or when an amount cannot be placed in a box. dry_run shows the lines and writes nothing. An agent may only dry-run. The result is UNVERIFIED and stays a draft",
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

fn amount(f: &Fields, k: &str) -> i64 {
    f.get(k).and_then(J::as_i64).unwrap_or(0)
}

/// An amount as the return takes it: whole kronor, the ore dropped toward zero.
fn whole(minor: i64) -> i64 {
    minor / 100 * 100
}

fn iso(d: Date) -> String {
    format!("{:04}-{:02}-{:02}", d.year, d.month, d.day)
}

struct Code {
    code: String,
    reverse_charge: bool,
    rate_bp: i64,
    base_box: Option<String>,
    base_credit: bool,
    vat_box: Option<String>,
    vat_account: Option<String>,
    vat_credit: bool,
}

/// One line of the answer: box id, box number, kind, amount (ore) and the vouchers behind it.
pub type Line = (String, String, String, i64, Vec<String>);

/// What a computation found.
pub struct Computed {
    pub report_id: String,
    pub from: String,
    pub to: String,
    pub moves: usize,
    /// By box number, in the ledger's minor units.
    pub lines: Vec<Line>,
    pub notes: Vec<String>,
}

impl Computed {
    /// The sum of the whole kronor boxes of a kind.
    fn total(&self, kind: &str) -> i64 {
        self.lines
            .iter()
            .filter(|l| l.2 == kind)
            .map(|l| whole(l.3))
            .sum()
    }
}

fn side(credit: bool, debit_v: i64, credit_v: i64) -> i64 {
    if credit {
        credit_v - debit_v
    } else {
        debit_v - credit_v
    }
}

fn list(env: Env<'_>, model: &str) -> Result<Vec<(String, Fields)>, String> {
    env.store.backend().list(model).map_err(|e| {
        format!(
            "cannot read {model}: {e} (are the accounting and accounting_se packages installed?)"
        )
    })
}

/// What the computation reads besides the entries: the chart of the return.
struct Chart {
    boxes: HashMap<String, Fields>,
    codes: Vec<Code>,
    by_tax: HashMap<String, usize>,
    /// Taxes of codes that map to no box: the user says they are not reported.
    unreported: HashSet<String>,
    /// Account id to its code and type.
    accounts: HashMap<String, (String, String)>,
    tax_names: HashMap<String, String>,
    /// The VAT accounts of the codes with a VAT box: a line there without a tax is looked for.
    vat_accounts: BTreeSet<String>,
    /// Those, and the balance sheet accounts that taxes book their VAT on.
    vat_like: BTreeSet<String>,
}

impl Chart {
    fn read(env: Env<'_>) -> Result<Chart, String> {
        let boxes: HashMap<String, Fields> = list(env, BOX_MODEL)?.into_iter().collect();
        let accounts: HashMap<String, (String, String)> = list(env, "accounting_account")?
            .into_iter()
            .map(|(id, f)| (id, (text(&f, "code"), text(&f, "account_type"))))
            .collect();
        let taxes: HashMap<String, Fields> = list(env, "accounting_tax")?.into_iter().collect();
        let mut problems: Vec<String> = Vec::new();
        let mut codes: Vec<Code> = Vec::new();
        let mut by_tax: HashMap<String, usize> = HashMap::new();
        let mut unreported = HashSet::new();
        // The VAT accounts of the codes left out below, still watched for lines without a tax.
        let mut left_out = BTreeSet::new();
        for (_, f) in list(env, "accounting_se_vat_code")? {
            let name = text(&f, "code");
            let opt = |k: &str| Some(text(&f, k)).filter(|s| !s.is_empty());
            let tax = opt("tax_id");
            // A code that is switched off and names no tax: no ledger line can carry it, so it
            // is left out, whatever else it says (U057).
            if tax.is_none() && f.get("active").and_then(J::as_bool) == Some(false) {
                if opt("vat_box_id").is_some() {
                    left_out.extend(opt("vat_account_id"));
                }
                continue;
            }
            let c = Code {
                code: name.clone(),
                reverse_charge: text(&f, "treatment").starts_with("reverse_charge"),
                rate_bp: tax
                    .as_deref()
                    .and_then(|t| taxes.get(t))
                    .and_then(|t| t.get("rate_bp"))
                    .and_then(J::as_i64)
                    .unwrap_or_else(|| amount(&f, "rate_bp")),
                base_box: opt("base_box_id"),
                base_credit: text(&f, "base_side") == "credit",
                vat_box: opt("vat_box_id"),
                vat_account: opt("vat_account_id"),
                vat_credit: text(&f, "vat_side") == "credit",
            };
            if c.base_box.is_none() && c.vat_box.is_none() {
                unreported.extend(tax);
                continue; // maps to no box: exempt or none; nothing to sum
            }
            for (what, id) in [("base_box_id", &c.base_box), ("vat_box_id", &c.vat_box)] {
                if let Some(id) = id
                    && !boxes.contains_key(id)
                {
                    problems.push(format!(
                        "code {name}: {what} names a box that does not exist"
                    ));
                }
            }
            let Some(tax) = tax else {
                problems.push(format!(
                    "code {name}: maps to a box but has no tax_id, so no ledger line can carry it"
                ));
                continue;
            };
            if c.base_box.is_some() && text(&f, "base_side").is_empty() {
                problems.push(format!("code {name}: base_box_id is set without base_side"));
            }
            if c.vat_box.is_some() && (c.vat_account.is_none() || text(&f, "vat_side").is_empty()) {
                problems.push(format!(
                    "code {name}: vat_box_id is set without vat_account_id and vat_side"
                ));
            }
            if let Some(prev) = by_tax.insert(tax, codes.len()) {
                problems.push(format!(
                    "codes {} and {name} use the same tax_id, so a line cannot tell them apart",
                    codes[prev].code
                ));
            }
            codes.push(c);
        }
        if codes.is_empty() && problems.is_empty() {
            return Err("no VAT code maps to a box: create accounting_se_vat_box and accounting_se_vat_code rows first (the package seeds none)".into());
        }
        if !problems.is_empty() {
            problems.sort();
            return Err(format!("not computed: {}", problems.join("; ")));
        }
        let vat_accounts: BTreeSet<String> = codes
            .iter()
            .filter(|c| c.vat_box.is_some())
            .filter_map(|c| c.vat_account.clone())
            .chain(left_out)
            .collect();
        let mut vat_like = vat_accounts.clone();
        for t in taxes.values() {
            let a = text(t, "tax_account_id");
            let profit_and_loss = accounts
                .get(&a)
                .is_some_and(|(_, k)| k.starts_with("income") || k.starts_with("expense"));
            if !a.is_empty() && !profit_and_loss {
                vat_like.insert(a);
            }
        }
        Ok(Chart {
            boxes,
            codes,
            by_tax,
            unreported,
            accounts,
            tax_names: taxes
                .into_iter()
                .map(|(id, f)| (id, text(&f, "name")))
                .collect(),
            vat_accounts,
            vat_like,
        })
    }

    fn account_code(&self, id: &str) -> String {
        self.accounts
            .get(id)
            .map(|(code, _)| code.clone())
            .unwrap_or_else(|| id.to_string())
    }

    fn on_balance_sheet(&self, account: &str) -> bool {
        self.accounts.get(account).is_some_and(|(_, k)| {
            k.starts_with("asset") || k.starts_with("liability") || k == "equity"
        })
    }

    fn box_number(&self, id: &str) -> String {
        self.boxes
            .get(id)
            .map(|b| text(b, "box"))
            .unwrap_or_else(|| id.to_string())
    }

    /// The code that says which input box takes what stands on `account`, when the codes with
    /// that VAT account and an input box agree.
    fn input_code(&self, account: &str) -> Option<&Code> {
        let found: Vec<&Code> = self
            .codes
            .iter()
            .filter(|c| c.vat_account.as_deref() == Some(account))
            .filter(|c| {
                c.vat_box
                    .as_ref()
                    .and_then(|b| self.boxes.get(b))
                    .is_some_and(|b| text(b, "kind") == "input")
            })
            .collect();
        let first = *found.first()?;
        found
            .iter()
            .all(|c| c.vat_box == first.vat_box && c.vat_credit == first.vat_credit)
            .then_some(first)
    }
}

type Vouchers = BTreeSet<String>;

/// The boxes of the ledger between two days.
struct Summed {
    moves: usize,
    lines: Vec<Line>,
    notes: Vec<String>,
}

/// The currency the return is in: the books of the report's company; without one, the one
/// currency all companies share, else kronor (the Swedish return is in SEK).
fn currency_of(env: Env<'_>, report: &Fields) -> Result<String, String> {
    let companies = list(env, "accounting_se_company")?;
    let own = text(report, "company_id");
    let chosen: BTreeSet<String> = companies
        .iter()
        .filter(|(id, _)| own.is_empty() || *id == own)
        .map(|(_, f)| text(f, "currency"))
        .filter(|c| !c.is_empty())
        .collect();
    Ok(match chosen.iter().next() {
        Some(c) if chosen.len() == 1 => c.clone(),
        _ => "SEK".to_string(),
    })
}

/// Sum the posted entries from `from` to `to`; every refusal is in words. `home` is the currency
/// of the return: a journal that names another currency holds amounts that are not converted.
fn sum_boxes(
    env: Env<'_>,
    chart: &Chart,
    home: &str,
    from: Date,
    to: Date,
) -> Result<Summed, String> {
    let other_currency: HashMap<String, String> = list(env, "accounting_journal")?
        .into_iter()
        .filter_map(|(id, f)| foreign(&f, home).map(|c| (id, c)))
        .collect();
    // id -> voucher label and the currency of its journal when it is not the return's.
    let mut moves: HashMap<String, (String, Option<String>)> = HashMap::new();
    for (id, f) in list(env, "accounting_move")? {
        if !matches!(text(&f, "state").as_str(), "posted" | "reversed") {
            continue;
        }
        let Some(d) = from_iso(&text(&f, "date")) else {
            return Err(format!("move {id} has no valid date"));
        };
        if d < from || d > to {
            continue;
        }
        let (n, r) = (text(&f, "number"), text(&f, "reference"));
        let label = match (n.is_empty(), r.is_empty()) {
            (false, false) => format!("{n} ({r})"),
            (false, true) => n,
            (true, false) => r,
            (true, true) => id.clone(),
        };
        let currency = other_currency.get(&text(&f, "journal_id")).cloned();
        moves.insert(id, (label, currency));
    }
    let mut per_move: BTreeMap<String, Vec<Fields>> = BTreeMap::new();
    for (_, f) in list(env, "accounting_move_line")? {
        let mid = text(&f, "move_id");
        if moves.contains_key(&mid) {
            per_move.entry(mid).or_default().push(f);
        }
    }

    let mut problems: Vec<String> = Vec::new();
    let mut sums: BTreeMap<String, (i64, Vouchers)> = BTreeMap::new();
    for c in &chart.codes {
        for id in c.base_box.iter().chain(c.vat_box.iter()) {
            sums.entry(id.clone()).or_default();
        }
    }
    // What is left out, by (currency, tax, account) and (tax, account), with the net so that a
    // reversal inside the period takes its entry out again.
    let mut in_other_currency: BTreeMap<(String, String, String), (i128, Vouchers)> =
        BTreeMap::new();
    let mut without_code: BTreeMap<(String, String), (i128, Vouchers)> = BTreeMap::new();
    let mut moved: BTreeMap<(usize, String), Vouchers> = BTreeMap::new();
    let mut mismatched: BTreeMap<usize, Vouchers> = BTreeMap::new();

    for (mid, lines) in &per_move {
        let (label, currency) = &moves[mid];
        let taxes_here: BTreeSet<String> = lines
            .iter()
            .map(|l| text(l, "tax_id"))
            .filter(|t| !t.is_empty())
            .collect();
        // The base lines and the VAT of each code in this entry.
        let mut base: BTreeMap<usize, Vec<(i64, String)>> = BTreeMap::new();
        let mut vat: BTreeMap<usize, i128> = BTreeMap::new();
        for l in lines {
            let (acc, tax) = (text(l, "account_id"), text(l, "tax_id"));
            let (dr, cr) = (amount(l, "debit"), amount(l, "credit"));
            let net = i128::from(dr) - i128::from(cr);
            let leave_out = |into: &mut (i128, Vouchers)| {
                into.0 += net;
                into.1.insert(label.clone());
            };
            if let Some(currency) = currency {
                if !tax.is_empty() || chart.vat_like.contains(&acc) {
                    let key = (currency.clone(), tax, acc);
                    leave_out(in_other_currency.entry(key).or_default());
                }
                continue;
            }
            let i = if tax.is_empty() {
                if !chart.vat_accounts.contains(&acc) {
                    continue;
                }
                let cands: Vec<usize> = chart
                    .codes
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| c.vat_box.is_some() && c.vat_account.as_deref() == Some(&acc))
                    .filter(|(i, _)| {
                        chart
                            .by_tax
                            .iter()
                            .any(|(t, j)| j == i && taxes_here.contains(t))
                    })
                    .map(|(i, _)| i)
                    .collect();
                let [i] = cands[..] else {
                    problems.push(format!(
                        "voucher {label}: a line on a VAT account has no tax_id and the move does not point to exactly one code"
                    ));
                    continue;
                };
                i
            } else if let Some(&i) = chart.by_tax.get(&tax) {
                i
            } else {
                if !chart.unreported.contains(&tax) || chart.vat_like.contains(&acc) {
                    leave_out(without_code.entry((tax, acc)).or_default());
                }
                continue;
            };
            let c = &chart.codes[i];
            let own = c.vat_account.as_deref() == Some(acc.as_str());
            let (target, v) = match (&c.vat_box, &c.base_box) {
                (Some(vb), _) if own => {
                    let v = side(c.vat_credit, dr, cr);
                    *vat.entry(i).or_default() += i128::from(v);
                    (vb, v)
                }
                (vat_box, _) if !own && chart.vat_like.contains(&acc) => {
                    if c.reverse_charge {
                        let Some(input) = chart.input_code(&acc) else {
                            problems.push(words::no_input_box(
                                label,
                                &chart.account_code(&acc),
                                &c.code,
                            ));
                            continue;
                        };
                        let Some(vb) = &input.vat_box else { continue };
                        (vb, side(input.vat_credit, dr, cr))
                    } else if let Some(vb) = vat_box {
                        moved.entry((i, acc)).or_default().insert(label.clone());
                        let v = side(c.vat_credit, dr, cr);
                        *vat.entry(i).or_default() += i128::from(v);
                        (vb, v)
                    } else {
                        problems.push(words::no_vat_box(label, &chart.account_code(&acc), &c.code));
                        continue;
                    }
                }
                (_, Some(bb)) => {
                    let v = side(c.base_credit, dr, cr);
                    base.entry(i).or_default().push((v, acc));
                    (bb, v)
                }
                _ => continue,
            };
            let e = sums.entry(target.clone()).or_default();
            match e.0.checked_add(v) {
                Some(s) => e.0 = s,
                None => problems.push(format!("the sum of box {target} overflows")),
            }
            e.1.insert(label.clone());
        }
        // The VAT of a code with a base and a VAT box should be its rate of its base.
        for (i, lines) in &base {
            let c = &chart.codes[*i];
            if c.vat_box.is_none() {
                continue;
            }
            let total: i128 = lines.iter().map(|(v, _)| i128::from(*v)).sum();
            let booked = vat.get(i).copied().unwrap_or(0);
            let tolerance = lines.len() as i128 + 1;
            let fits =
                |base: i128| (booked - base * i128::from(c.rate_bp) / 10_000).abs() <= tolerance;
            if fits(total) {
                continue;
            }
            // One balance sheet line that explains the difference is the input VAT of a reverse
            // charge standing on an account no code or tax names.
            let input = lines.iter().find(|(v, acc)| {
                c.reverse_charge && chart.on_balance_sheet(acc) && fits(total - i128::from(*v))
            });
            match input {
                Some((v, acc)) => problems.push(words::input_as_base(
                    label,
                    &words::amount(*v),
                    &chart.account_code(acc),
                    &c.code,
                )),
                None => {
                    mismatched.entry(*i).or_default().insert(label.clone());
                }
            }
        }
    }

    let mut currencies: BTreeMap<String, Vouchers> = BTreeMap::new();
    for ((currency, _, _), (net, vouchers)) in in_other_currency {
        if net != 0 {
            currencies.entry(currency).or_default().extend(vouchers);
        }
    }
    for (currency, vouchers) in currencies {
        let vouchers = words::listed(vouchers.iter(), NAMED);
        problems.push(words::foreign(&vouchers, &currency, home));
    }
    let mut uncoded: BTreeMap<String, Vouchers> = BTreeMap::new();
    let mut hidden: BTreeMap<(String, String), Vouchers> = BTreeMap::new();
    for ((tax, acc), (net, vouchers)) in without_code {
        if net == 0 {
            continue;
        }
        let name = chart
            .tax_names
            .get(&tax)
            .cloned()
            .unwrap_or_else(|| tax.clone());
        if chart.unreported.contains(&tax) {
            hidden
                .entry((name, chart.account_code(&acc)))
                .or_default()
                .extend(vouchers);
        } else {
            uncoded.entry(name).or_default().extend(vouchers);
        }
    }
    for (tax, vouchers) in uncoded {
        problems.push(words::no_code(&tax, &words::listed(vouchers.iter(), NAMED)));
    }
    for ((tax, account), vouchers) in hidden {
        let vouchers = words::listed(vouchers.iter(), NAMED);
        problems.push(words::unreported(&tax, &account, &vouchers));
    }

    let mut out: Vec<Line> = Vec::new();
    for (id, (sum, vouchers)) in sums {
        let bf = &chart.boxes[&id];
        if bf.get("not_used").and_then(J::as_bool) == Some(true)
            && (sum != 0 || !vouchers.is_empty())
        {
            problems.push(format!(
                "box {} is marked not used but receives an amount",
                text(bf, "box")
            ));
        }
        out.push((
            id,
            text(bf, "box"),
            text(bf, "kind"),
            sum,
            vouchers.into_iter().collect(),
        ));
    }
    if !problems.is_empty() {
        problems.sort();
        problems.dedup();
        return Err(format!("not computed: {}", problems.join("; ")));
    }
    out.sort_by(|a, b| a.1.cmp(&b.1));

    let mut notes = Vec::new();
    for ((i, acc), vouchers) in moved {
        let c = &chart.codes[i];
        notes.push(words::moved(
            &c.code,
            &chart.account_code(&acc),
            &c.vat_account
                .as_deref()
                .map(|a| chart.account_code(a))
                .unwrap_or_default(),
            &c.vat_box
                .as_deref()
                .map(|b| chart.box_number(b))
                .unwrap_or_default(),
            &words::listed(vouchers.iter(), NAMED),
        ));
    }
    for (i, vouchers) in mismatched {
        let c = &chart.codes[i];
        notes.push(words::mismatch(
            &c.code,
            &words::rate(c.rate_bp),
            &words::listed(vouchers.iter(), NAMED),
        ));
    }
    Ok(Summed {
        moves: moves.len(),
        lines: out,
        notes,
    })
}

/// The days of a report.
fn days(report: &Fields) -> Result<(Date, Date), String> {
    let (Some(from), Some(to)) = (
        from_iso(&text(report, "start_on")),
        from_iso(&text(report, "end_on")),
    ) else {
        return Err("the report needs start_on and end_on".into());
    };
    if to < from {
        return Err("end_on is before start_on".into());
    }
    Ok((from, to))
}

/// The days of a report when they make a period of its kind: a calendar month, a calendar
/// quarter, or whole months of a year (a financial year may be broken and up to 18 months).
fn period(report: &Fields) -> Result<(Date, Date), String> {
    let (from, to) = days(report)?;
    let whole_months = from.day == 1 && Date::new(to.year, to.month, to.day + 1).is_none();
    let months = (i32::from(to.year) - i32::from(from.year)) * 12 + i32::from(to.month)
        - i32::from(from.month)
        + 1;
    match text(report, "period_kind").as_str() {
        "month" if !(whole_months && months == 1) => Err(words::month_shape()),
        "quarter" if !(whole_months && months == 3 && (from.month - 1) % 3 == 0) => {
            Err(words::quarter_shape())
        }
        "year" if !(whole_months && months <= 18) => Err(words::year_shape()),
        _ => Ok((from, to)),
    }
}

/// Two reports of one company; an empty company is every company.
fn same_company(a: &Fields, b: &Fields) -> bool {
    let (x, y) = (text(a, "company_id"), text(b, "company_id"));
    x.is_empty() || y.is_empty() || x == y
}

/// The other reports of the company in one of `states` that share days with `from..=to`, each
/// with its days.
fn neighbours<'a>(
    reports: &'a [(String, Fields)],
    me: &'a str,
    of: &'a Fields,
    states: &'a [&'a str],
    from: Date,
    to: Date,
) -> impl Iterator<Item = (&'a Fields, (Date, Date))> {
    reports
        .iter()
        .filter(move |(id, f)| {
            id != me && states.contains(&text(f, "state").as_str()) && same_company(of, f)
        })
        .filter_map(|(_, f)| days(f).ok().map(|d| (f, d)))
        .filter(move |(_, (f, t))| *f <= to && from <= *t)
}

/// Sum the ledger for one report. Reads only; every refusal is in words.
pub fn compute_lines(env: Env<'_>, p: &Principal, report: &str) -> Result<Computed, String> {
    if !p.allows(GROUP) {
        return Err(format!(
            "computing a VAT report needs the {GROUP} group (an agent needs it in its scopes)"
        ));
    }
    let reports = list(env, REPORT)?;
    let (rid, rf) = reports
        .iter()
        .find(|(id, f)| id == report || text(f, "name") == report)
        .ok_or_else(|| format!("no VAT report {report:?} (give its id or its name)"))?;
    let state = text(rf, "state");
    if state != "draft" {
        return Err(format!(
            "the report {} is {state}; only a draft is recomputed (withdraw a proposed one first)",
            text(rf, "name")
        ));
    }
    let (from, to) = period(rf)?;
    let chart = Chart::read(env)?;
    let summed = sum_boxes(env, &chart, &currency_of(env, rf)?, from, to)?;
    let mut notes = vec![words::unverified()];
    if chart
        .boxes
        .values()
        .any(|b| text(b, "review") != "verified")
    {
        notes.push(words::box_unverified());
    }
    notes.push(words::whole_kronor());
    for (other, d) in neighbours(&reports, rid, rf, &["approved", "filed"], from, to) {
        if d == (from, to) {
            notes.push(words::correction(
                &text(other, "name"),
                &text(other, "state"),
            ));
        }
    }
    notes.extend(summed.notes);
    Ok(Computed {
        report_id: rid.clone(),
        from: iso(from),
        to: iso(to),
        moves: summed.moves,
        lines: summed.lines,
        notes,
    })
}

/// The vouchers of a box, one per line, cut to what the field holds; `... +N` says how many more.
fn voucher_text(vouchers: &[String]) -> String {
    let room = DEFAULT_LONGTEXT_MAX as usize - 24;
    let mut out = String::new();
    let mut used = 0;
    for (n, v) in vouchers.iter().enumerate() {
        let size = v.chars().count() + 1;
        if used + size > room {
            out.push_str(&format!("\n\u{2026} +{}", vouchers.len() - n));
            break;
        }
        if n > 0 {
            out.push('\n');
        }
        out.push_str(v);
        used += size;
    }
    out
}

/// Replace the lines of the report and clear `boxes_confirmed`, in one batch.
fn write(env: Env<'_>, p: &Principal, done: &Computed) -> Result<(), String> {
    let mut ops: Vec<Op> = list(env, LINE)?
        .into_iter()
        .filter(|(_, f)| text(f, "report_id") == done.report_id)
        .map(|(id, _)| Op::Delete {
            model: LINE.into(),
            id,
        })
        .collect();
    let records: Vec<(&str, String, Value)> = done
        .lines
        .iter()
        .map(|(bid, _, kind, sum, v)| {
            let line = json!({"report_id": done.report_id, "box_id": bid, "kind": kind,
                              "amount": sum, "vouchers": voucher_text(v)});
            (
                LINE,
                uuid::Uuid::now_v7().to_string(),
                Value::from_json(&line),
            )
        })
        .collect();
    let mut patch = Fields::new();
    patch.insert("boxes_confirmed".into(), J::Bool(false));
    // The mark of a computed report, whose figures are compared with the ledger before it is
    // proposed or approved. A package without the field is left as it is.
    let marked = env
        .d
        .model_fields(REPORT)
        .is_some_and(|f| f.iter().any(|f| f.name == "computed_on"));
    if marked {
        patch.insert("computed_on".into(), J::String(env.d.today()));
    }
    ops.push(Op::Patch {
        model: REPORT.into(),
        id: done.report_id.clone(),
        patch,
        expect: vec![("state".into(), J::String("draft".into()))],
    });
    env.d.create_checked(env.store, p, &records, ops)
}

/// Compute, and unless `dry_run` replace the lines of the report. The whole run holds the write
/// lock, so two runs leave one set of lines and nothing is posted between the sum and the write.
pub fn compute(
    env: Env<'_>,
    p: &Principal,
    report: &str,
    dry_run: bool,
) -> Result<Computed, String> {
    if dry_run {
        return compute_lines(env, p, report);
    }
    env.d.serialized(|| {
        let done = compute_lines(env, p, report)?;
        write(env, p, &done)?;
        Ok(done)
    })?
}

/// Refuse to propose or approve a report whose days are no period, overlap another return in
/// part, or whose computed figures are not what the ledger gives for its days now. A report typed
/// by hand keeps the figures it was given.
fn still_true(env: Env<'_>, id: &str) -> Result<(), String> {
    let reports = list(env, REPORT)?;
    let Some((_, rf)) = reports.iter().find(|(i, _)| i == id) else {
        return Ok(()); // the command says that there is no such record
    };
    let (from, to) = period(rf)?;
    let states = ["proposed", "approved", "filed"];
    if let Some((other, _)) =
        neighbours(&reports, id, rf, &states, from, to).find(|(_, d)| *d != (from, to))
    {
        return Err(words::overlap(&text(other, "name"), &text(other, "state")));
    }
    let lines: Vec<Fields> = list(env, LINE)?
        .into_iter()
        .map(|(_, f)| f)
        .filter(|f| text(f, "report_id") == id)
        .collect();
    let computed = !text(rf, "computed_on").is_empty()
        || lines.iter().any(|l| !text(l, "vouchers").is_empty());
    if !computed {
        return Ok(());
    }
    let chart = Chart::read(env)?;
    let summed = sum_boxes(env, &chart, &currency_of(env, rf)?, from, to)?;
    let mut stored: BTreeMap<String, i64> = BTreeMap::new();
    for l in &lines {
        let e = stored.entry(text(l, "box_id")).or_default();
        *e = e.saturating_add(amount(l, "amount"));
    }
    stored.retain(|_, v| *v != 0);
    let now: BTreeMap<String, i64> = summed
        .lines
        .iter()
        .filter(|l| l.3 != 0)
        .map(|l| (l.0.clone(), l.3))
        .collect();
    let differ: BTreeSet<String> = stored
        .keys()
        .chain(now.keys())
        .filter(|k| stored.get(*k) != now.get(*k))
        .map(|k| chart.box_number(k))
        .collect();
    if differ.is_empty() {
        Ok(())
    } else {
        Err(words::stale(
            &differ.into_iter().collect::<Vec<_>>().join(", "),
        ))
    }
}

fn argument(input: &Value, name: &str) -> Option<String> {
    let Value::Map(m) = input else {
        return None;
    };
    match m.get(name) {
        Some(Value::Text(t)) if !t.is_empty() => Some(t.clone()),
        _ => None,
    }
}

/// Refuse to post an entry with a tax into days that an approved or filed return covers, unless a
/// new report of the same days is being made: the VAT would reach no return.
fn into_a_return(env: Env<'_>, input: &Value) -> Result<(), String> {
    let Some(id) = argument(input, "id") else {
        return Ok(());
    };
    let Ok(reports) = env.store.backend().list(REPORT) else {
        return Ok(()); // accounting_se is not installed
    };
    let covering = ["approved", "filed"];
    if !reports
        .iter()
        .any(|(_, f)| covering.contains(&text(f, "state").as_str()))
    {
        return Ok(());
    }
    let b = env.store.backend();
    let Some(entry) = b.get("accounting_move", &id).map_err(|e| e.to_string())? else {
        return Ok(());
    };
    let date = argument(input, "date").unwrap_or_else(|| text(&entry, "date"));
    let Some(date) = from_iso(&date) else {
        return Ok(());
    };
    let taxed = b
        .find("accounting_move_line", "move_id", &J::String(id))
        .map_err(|e| e.to_string())?
        .iter()
        .any(|(_, l)| !text(l, "tax_id").is_empty());
    if !taxed {
        return Ok(());
    }
    for (rid, f) in &reports {
        if !covering.contains(&text(f, "state").as_str()) {
            continue;
        }
        let Ok((from, to)) = days(f) else { continue };
        if date < from || date > to {
            continue;
        }
        let corrected = neighbours(&reports, rid, f, &["draft", "proposed"], from, to)
            .any(|(_, d)| d == (from, to));
        if !corrected {
            return Err(words::into_return(
                &iso(date),
                &text(f, "name"),
                &text(f, "state"),
            ));
        }
    }
    Ok(())
}

/// Tie the rules of a return to the commands of the packages. A wrapper and a screen stay when a
/// package is installed again, unlike a guard of its command.
fn tie(d: &Arc<Dispatcher>, store: &Store) {
    for command in [
        "accounting_se_vat_report.propose",
        "accounting_se_vat_report.approve",
    ] {
        let (st, dw) = (store.clone(), Arc::downgrade(d));
        d.around(
            command,
            Box::new(move |_, input, run| {
                let d = dw.upgrade().ok_or("the dispatcher is gone")?;
                d.serialized(|| {
                    if let Some(id) = argument(input, "id") {
                        still_true(Env { d: &d, store: &st }, &id)?;
                    }
                    run(input)
                })?
            }),
        );
    }
    let (st, dw) = (store.clone(), Arc::downgrade(d));
    d.screen(
        "accounting_move.post",
        Box::new(move |_, input| {
            let d = dw.upgrade().ok_or("the dispatcher is gone")?;
            into_a_return(Env { d: &d, store: &st }, input)?;
            Ok(None)
        }),
    );
    // Posting, cancelling and reversing as an edit of the state go through the update; a command
    // has one screen, so the bank's check of the last two is here too.
    let (st, dw) = (store.clone(), Arc::downgrade(d));
    d.screen(
        "accounting_move.update",
        Box::new(move |_, input| {
            let d = dw.upgrade().ok_or("the dispatcher is gone")?;
            let env = Env { d: &d, store: &st };
            match argument(input, "state").as_deref() {
                Some("posted") => into_a_return(env, input)?,
                Some(to @ ("cancelled" | "reversed")) => {
                    if let Some(id) = argument(input, "id") {
                        crate::bank_matching::named_by_the_bank(env, &id, to)?;
                    }
                }
                _ => {}
            }
            Ok(None)
        }),
    );
}

pub fn register(d: &Arc<Dispatcher>, store: &Store) {
    let m = module();
    tie(d, store);
    let (weak, st): (Weak<Dispatcher>, Store) = (Arc::downgrade(d), store.clone());
    d.register_with_actor(
        &m,
        MODEL,
        "compute",
        Box::new(move |input| {
            let Value::Map(map) = input else {
                return Err("report is required".into());
            };
            let Some(Value::Text(report)) = map.get("report") else {
                return Err("report is required: the id or the name of the VAT report".into());
            };
            let dry = crate::sie::yes_no(map.get("dry_run"), "dry_run")?;
            let a = Actor::from_input(input);
            if a.agent && !dry {
                return Err("an agent may only dry-run the VAT computation (dry_run=true); ask the person to run it".into());
            }
            let groups: Vec<&str> = a.groups.iter().map(String::as_str).collect();
            let p = Principal::user(&a.caller, &groups);
            let d = weak.upgrade().ok_or("the dispatcher is gone")?;
            let done = compute(Env { d: &d, store: &st }, &p, report, dry)?;
            let lines = done
                .lines
                .iter()
                .map(|(_, bx, kind, sum, v)| {
                    Value::map([
                        ("box", Value::text(bx)),
                        ("kind", Value::text(kind)),
                        ("amount", Value::Int(whole(*sum))),
                        (
                            "vouchers",
                            Value::List(v.iter().map(|s| Value::text(s)).collect()),
                        ),
                    ])
                })
                .collect();
            let (out, inp) = (done.total("output"), done.total("input"));
            Ok(Value::map([
                ("ok", Value::Bool(true)),
                ("written", Value::Bool(!dry)),
                (
                    "period",
                    Value::text(&format!("{} to {}", done.from, done.to)),
                ),
                ("moves", Value::Int(done.moves as i64)),
                ("lines", Value::List(lines)),
                ("output_vat", Value::Int(out)),
                ("input_vat", Value::Int(inp)),
                ("vat_to_pay", Value::Int(out - inp)),
                (
                    "notes",
                    Value::List(done.notes.iter().map(|s| Value::text(s)).collect()),
                ),
            ]))
        }),
    );
}
