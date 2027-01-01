//! The typed command `time_billing.create_invoice`: bill approved time as a DRAFT customer invoice
//! (docs/spec/accounting-se.md section 7, stage 8).
//!
//! The `timesheets` entry has minutes, a billable flag and an approval state, but no rate and no
//! customer. Since projects 0.6.0 a `projects_project` may name its `customer_id` (a `party`) and
//! its `hourly_rate` (K62); the caller's `customer` and `hourly_rate_minor` win over them, and
//! one of the two must give each. The currency is the caller's, else the instance currency. The
//! command picks the billable, approved entries of one project in a period that no earlier run
//! has billed, creates a draft `invoice` with one `invoice_line` per entry, or per task with
//! `per = "task"` (quantity 1, the amount in the unit price: the line quantity is a whole number
//! and hours are not), and writes one link row per entry (`time_billing`: entry id, invoice id).
//! An entry is billed at most once: a link counts while its invoice exists and is not cancelled,
//! and a later run takes over the row of one that does not (D122). Entries of 0 minutes are left
//! out. A task with approved time that is not billed is moved to another project only by a holder
//! of `timesheets.manager`, since the time follows the task to another customer and rate. Posting
//! the invoice is `invoice.post`, as for any invoice. An agent may only dry-run.
//!
//! Amounts are integer minor units: `minutes * rate / 60`, rounded half up per entry. Hours are
//! shown as an `obop_values::Decimal` of two places. No float is used.

use crate::sie::Env;
use crate::vat_text::say;
use obop_commands::{Actor, Dispatcher, Principal, Store, Value};
use obop_registry::{CommandDef, FieldDef, FieldKind, ModelDef, Module};
use obop_storage::{Backend, Fields, Op};
use obop_types::DataClass;
use obop_values::decimal::div_round;
use obop_values::{Decimal, Round};
use serde_json::{Value as J, json};
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Weak};

const MODEL: &str = "time_billing";
/// The notes of a bill, in the order of `say`: en, de, fr, pl, fi, sv, es.
const LINE_NOTE: [&str; 7] = [
    "each line is minutes times the rate over 60, rounded half up to a minor unit; the invoice has no VAT, due date or issue date of its own and is a draft until it is posted",
    "jede Zeile ist Minuten mal Stundensatz durch 60, kaufmännisch auf die kleinste Währungseinheit gerundet; die Rechnung hat keine eigene Steuer, Fälligkeit oder Rechnungsdatum und bleibt ein Entwurf, bis sie gebucht ist",
    "chaque ligne vaut les minutes fois le taux divisé par 60, arrondi à la plus petite unité monétaire (la moitié vers le haut) ; la facture n’a ni TVA, ni échéance, ni date d’émission et reste un brouillon jusqu’à sa validation",
    "każda pozycja to minuty razy stawka podzielone przez 60, zaokrąglone do najmniejszej jednostki waluty (połówki w górę); faktura nie ma VAT, terminu ani daty wystawienia i jest wersją roboczą do czasu wystawienia",
    "jokainen rivi on minuutit kertaa tuntihinta jaettuna 60:llä, pyöristettynä pienimpään rahayksikköön (puolet ylöspäin); laskulla ei ole arvonlisäveroa, eräpäivää eikä laskun päivää, ja se on luonnos, kunnes se kirjataan",
    "varje rad är minuterna gånger timpriset delat med 60, avrundat till minsta valutaenhet (halva uppåt); fakturan har ingen moms, förfallodag eller fakturadatum och är ett utkast tills den utfärdas",
    "cada línea son los minutos por la tarifa entre 60, redondeado a la unidad mínima de la moneda (la mitad hacia arriba); la factura no tiene IVA, vencimiento ni fecha de emisión y es un borrador hasta que se contabilice",
];
const EMPTY_NOTE: [&str; 7] = [
    "approved time entries of 0 minutes left out: {n}",
    "genehmigte Zeiteinträge mit 0 Minuten ausgelassen: {n}",
    "saisies de temps approuvées de 0 minute laissées de côté : {n}",
    "pominięte zatwierdzone wpisy czasu o 0 minutach: {n}",
    "0 minuutin hyväksytyt tuntikirjaukset jätetty pois: {n}",
    "godkända tidrapporter på 0 minuter har utelämnats: {n}",
    "registros de tiempo aprobados de 0 minutos omitidos: {n}",
];
/// Why there is no bill, when unmarked time was left out too (the back office translates the
/// sentence alone itself).
const NOTHING: [&str; 7] = [
    "no approved, billable, unbilled time entries of this project in the period",
    "keine genehmigten, abrechenbaren und noch nicht abgerechneten Zeiteinträge dieses Projekts im Zeitraum",
    "aucune saisie de temps approuvée, facturable et non facturée pour ce projet sur la période",
    "brak zatwierdzonych, rozliczalnych i niezafakturowanych wpisów czasu tego projektu w tym okresie",
    "projektilla ei ole jaksolla hyväksyttyjä, laskutettavia ja vielä laskuttamattomia tuntikirjauksia",
    "inga godkända, debiterbara och ännu ofakturerade tidrapporter för projektet under perioden",
    "no hay registros de tiempo aprobados, facturables y sin facturar de este proyecto en el periodo",
];
const UNMARKED_NOTE: [&str; 7] = [
    "approved time entries not marked billable, left out: {n} ({hours} h)",
    "genehmigte, nicht als abrechenbar markierte Zeiteinträge ausgelassen: {n} ({hours} h)",
    "saisies de temps approuvées non marquées facturables, laissées de côté : {n} ({hours} h)",
    "pominięte zatwierdzone wpisy czasu nieoznaczone do rozliczenia: {n} ({hours} h)",
    "hyväksytyt tuntikirjaukset, joita ei ole merkitty laskutettaviksi, jätetty pois: {n} ({hours} h)",
    "godkända tidrapporter som inte är markerade som debiterbara har utelämnats: {n} ({hours} h)",
    "registros de tiempo aprobados no marcados como facturables, omitidos: {n} ({hours} h)",
];

/// Where else the project has unbilled time, when the period has none (U226).
const ELSEWHERE: [&str; 7] = [
    "there is unbilled time from {from} to {to}",
    "nicht abgerechnete Zeit gibt es vom {from} bis zum {to}",
    "il reste du temps non facturé du {from} au {to}",
    "niezafakturowany czas przypada na okres od {from} do {to}",
    "laskuttamatonta aikaa on ajalta {from}–{to}",
    "ofakturerad tid finns från {from} till {to}",
    "hay tiempo sin facturar del {from} al {to}",
];
const ALL_BILLED: [&str; 7] = [
    "all approved, billable time is billed already",
    "die gesamte genehmigte, abrechenbare Zeit ist bereits abgerechnet",
    "tout le temps approuvé et facturable est déjà facturé",
    "cały zatwierdzony czas do rozliczenia jest już zafakturowany",
    "kaikki hyväksytty laskutettava aika on jo laskutettu",
    "all godkänd, debiterbar tid är redan fakturerad",
    "todo el tiempo aprobado y facturable ya está facturado",
];

/// Time entries by id.
type Entries = Vec<(String, Fields)>;

const GROUP: &str = "invoicing.user";
const MANAGER: &str = "timesheets.manager";

/// The inputs `create_invoice` takes; a call that names another one is refused.
const INPUTS: [&str; 9] = [
    "project",
    "customer",
    "from",
    "to",
    "hourly_rate_minor",
    "currency",
    "per",
    "description",
    "dry_run",
];

pub fn module() -> Module {
    let f = |name, description| FieldDef::new(name, description, DataClass::None, false, GROUP);
    Module {
        id: "time_billing".into(),
        name: "Time to invoice".into(),
        description: "Bills approved time entries as a draft customer invoice".into(),
        models: vec![ModelDef {
            name: MODEL,
            description: "`create_invoice` bills the approved, billable, not yet billed `timesheets_entry` rows of one project in a period as a DRAFT `invoice` with one line per entry, at the hourly rate you give. Rows of this model are the link from an entry to the invoice that billed it (one each). Needs the invoicing module and the projects and timesheets packages",
            read_group: GROUP,
            write_group: GROUP,
            access: None,
            fields: vec![
                f("project", "Input: the id, code or name of the project"),
                f(
                    "customer",
                    "Input: the id or the name of the customer (a party); the project's customer when left out",
                ),
                f("from", "Input: first day of the period, YYYY-MM-DD"),
                f("to", "Input: last day of the period, YYYY-MM-DD"),
                f(
                    "hourly_rate_minor",
                    "Input: the price of one hour in minor currency units; the project's hourly rate (in the instance currency) when left out",
                )
                .kind(FieldKind::Number),
                f(
                    "currency",
                    "Input, optional: ISO 4217 code written on the invoice; the instance currency when left out",
                ),
                f(
                    "per",
                    "Input, optional: entry (the default, one invoice line per time entry), task (one line per task, its minutes added up) or hours (one line for the period with the hours rounded up to whole hours)",
                ),
                f(
                    "description",
                    "Input, optional with per=hours: the text of the single invoice line; Datakonsult - <project>, <from> till <to> when left out",
                ),
                f("dry_run", "Input: only show the lines, write nothing").kind(FieldKind::Bool),
                f("entry_id", "Link: the time entry id"),
                f("invoice_id", "Link and answer: the draft invoice id"),
                f("billed", "Answer of get: whether the entry is billed").kind(FieldKind::Bool),
                f("ok", "Answer: whether the invoice was built").kind(FieldKind::Bool),
                f("written", "Answer: whether the invoice was created").kind(FieldKind::Bool),
                f("entries", "Answer: how many entries are billed").kind(FieldKind::Number),
                f("minutes", "Answer: the minutes billed").kind(FieldKind::Number),
                f(
                    "hours",
                    "Answer: the hours billed, as a decimal with two places",
                ),
                f("net", "Answer: the invoice total in minor units").kind(FieldKind::Number),
                f(
                    "lines",
                    "Answer: the invoice lines: description, minutes, amount",
                ),
                f("notes", "Answer: remarks (a list)"),
            ],
            commands: vec![
                CommandDef::new(
                    "get",
                    "Whether a time entry (entry: its id) is billed, and on which invoice: billed and invoice_id",
                    GROUP,
                ),
                CommandDef::new(
                    "create_invoice",
                    "Bill the approved, billable, not yet billed time entries of a project (project) between from and to as a draft invoice for a customer (customer, else the project's) at hourly_rate_minor (else the project's hourly rate); one line per entry, or per task with per=task. Refused in words when the customer, the rate, the period or the project is missing or unknown, when no entry qualifies (it names the days that have unbilled approved time), or when a billable entry in the period is not approved (drafts and entries waiting for approval are counted apart). dry_run shows the lines and writes nothing. An agent may only dry-run. The invoice stays a draft: posting is invoice.post",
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

/// Inputs as given.
#[derive(Default)]
pub struct Input {
    pub project: String,
    pub customer: String,
    pub from: String,
    pub to: String,
    pub hourly_rate_minor: Option<i64>,
    pub currency: String,
    /// One line per task instead of per entry.
    pub per_task: bool,
    /// One single line: the period's hours rounded up to whole hours at the rate.
    pub whole_hours: bool,
    /// The text of that single line; a Swedish default when empty.
    pub description: String,
    /// An agent asks: a refusal names no worker, as personal data is masked from agents (D40).
    pub agent: bool,
}

/// One planned invoice line.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    /// The time entries the line bills (one, or every entry of a task).
    pub entry_ids: Vec<String>,
    pub description: String,
    pub minutes: i64,
    pub amount: i64,
    /// Written as the line quantity and unit price; 1 and the amount unless whole hours are billed.
    pub quantity: i64,
    pub unit_price: i64,
}

pub struct Planned {
    pub party_id: String,
    pub currency: String,
    pub lines: Vec<Line>,
    pub minutes: i64,
    pub net: i64,
    pub notes: Vec<String>,
    /// Entries whose link names an invoice that does not stand, with that invoice.
    dead: HashMap<String, String>,
}

/// The links of billed entries (entry id to invoice id). A link counts while its invoice exists
/// and is not cancelled; one that does not is dead and gives its entry back.
#[derive(Default)]
struct Links {
    live: HashMap<String, String>,
    dead: HashMap<String, String>,
}

fn links(b: &dyn Backend) -> Result<Links, String> {
    let mut out = Links::default();
    let mut stands: HashMap<String, bool> = HashMap::new();
    for (_, f) in b.list(MODEL).map_err(|e| e.to_string())? {
        let (entry, invoice) = (text(&f, "entry_id"), text(&f, "invoice_id"));
        let live = match stands.get(&invoice) {
            Some(v) => *v,
            None => {
                let v = b
                    .get("invoice", &invoice)
                    .map_err(|e| e.to_string())?
                    .is_some_and(|i| text(&i, "state") != "cancelled");
                stands.insert(invoice.clone(), v);
                v
            }
        };
        match live {
            true => out.live.insert(entry, invoice),
            false => out.dead.insert(entry, invoice),
        };
    }
    Ok(out)
}

fn minutes_of(f: &Fields) -> i64 {
    f.get("minutes").and_then(J::as_i64).unwrap_or(0)
}

fn billable(f: &Fields) -> bool {
    f.get("billable").and_then(J::as_bool) == Some(true)
}

/// A blocked move must not disclose how long other people worked on this task.
fn has_unbilled_time(b: &dyn Backend, task: &str) -> Result<bool, String> {
    let billed = links(b)?.live;
    Ok(b.find("timesheets_entry", "task_id", &J::from(task))
        .map_err(|e| e.to_string())?
        .iter()
        .any(|(id, f)| {
            text(f, "state") == "approved"
                && billable(f)
                && !billed.contains_key(id)
                && minutes_of(f) > 0
        }))
}

/// The price of `minutes` at `rate` per hour, rounded half up, in integer minor units.
pub fn amount_of(minutes: i64, rate: i64) -> Result<i64, String> {
    let v = div_round(minutes as i128 * rate as i128, 60, Round::HalfUp);
    i64::try_from(v).map_err(|_| "an amount overflows".to_string())
}

/// Hours with two places: `90` minutes is `1.50`.
pub fn hours_of(minutes: i64) -> Result<Decimal, String> {
    Decimal::new(minutes as i128, 0)
        .ok_or("the minutes overflow")?
        .checked_div(Decimal::from_i64(60), 2, Round::HalfUp)
        .map_err(|e| e.to_string())
}

fn pick(
    rows: &[(String, Fields)],
    what: &str,
    key: &str,
    keys: &[&str],
) -> Result<(String, Fields), String> {
    if key.is_empty() {
        return Err(format!("{what} is required"));
    }
    let hits: Vec<_> = rows
        .iter()
        .filter(|(id, f)| id == key || keys.iter().any(|k| text(f, k) == key))
        .collect();
    match hits.as_slice() {
        [(id, f)] => Ok((id.clone(), f.clone())),
        [] => Err(format!(
            "no {what} {key:?} (give its id or {})",
            keys.join(" or ")
        )),
        _ => Err(format!("{what} {key:?} is ambiguous: give its id")),
    }
}

/// Build the plan. Reads only; every refusal is in words.
pub fn plan(env: Env<'_>, p: &Principal, i: &Input) -> Result<Planned, String> {
    if !p.allows(GROUP) || !p.allows(MANAGER) || !p.allows("timesheets.user") {
        return Err(format!(
            "billing time needs the {GROUP}, timesheets.user and {MANAGER} groups (an agent needs them in its scopes)"
        ));
    }
    let b = env.store.backend();
    let list = |m: &str| -> Result<Vec<(String, Fields)>, String> {
        b.list(m).map_err(|e| {
            format!("cannot read {m}: {e} (are the invoicing module and the projects and timesheets packages installed?)")
        })
    };
    if crate::sie::from_iso(&i.from).is_none() || crate::sie::from_iso(&i.to).is_none() {
        return Err("from and to are required as YYYY-MM-DD".into());
    }
    if i.from > i.to {
        return Err("from is after to".into());
    }
    let actor = Actor::of(p);
    let mut projects = list("projects_project")?;
    projects.retain(|(id, f)| {
        (id == &i.project || text(f, "code") == i.project || text(f, "name") == i.project)
            && env
                .d
                .record_visible(env.store, &actor, "projects_project", id)
    });
    let (pid, project) = pick(&projects, "project", &i.project, &["code", "name"])?;
    // The project's customer and rate stand in for what the call leaves out (projects 0.6.0).
    let rate = i
        .hourly_rate_minor
        .or_else(|| project.get("hourly_rate").and_then(J::as_i64))
        .ok_or("hourly_rate_minor is required (the price of one hour in minor currency units), or set the project's hourly rate")?;
    // The project's rate is a money field of the instance currency: it is not billed as another.
    let home = env.d.currency();
    if i.hourly_rate_minor.is_none() && !i.currency.is_empty() && i.currency != home {
        return Err(format!(
            "the project's hourly rate is in the instance currency {home}; to bill in {} give hourly_rate_minor",
            i.currency
        ));
    }
    if rate <= 0 {
        return Err("hourly_rate_minor must be greater than zero".into());
    }
    let customer = if i.customer.is_empty() {
        text(&project, "customer_id")
    } else {
        i.customer.clone()
    };
    if customer.is_empty() {
        return Err(
            "customer is required (the id or the name of a contact), or set the project's customer"
                .into(),
        );
    }
    let (party_id, _) = pick(&list("party")?, "customer", &customer, &["name"])?;
    let tasks: HashMap<String, String> = list("projects_task")?
        .into_iter()
        .filter(|(_, f)| text(f, "project_id") == pid)
        .map(|(id, f)| (id, text(&f, "title")))
        .collect();
    let Links { live, dead } = links(&*b)?;
    // The time of the project's tasks: what an earlier run billed and what is left, inside the
    // period and outside it.
    let (billed, unbilled): (Entries, Entries) = list("timesheets_entry")?
        .into_iter()
        .filter(|(_, f)| tasks.contains_key(&text(f, "task_id")))
        .partition(|(id, _)| live.contains_key(id));
    let (inside, outside): (Entries, Entries) = unbilled.into_iter().partition(|(_, f)| {
        let d = text(f, "worked_on");
        d >= i.from && d <= i.to
    });
    let (mut entries, others): (Entries, Entries) =
        inside.into_iter().partition(|(_, f)| billable(f));
    // Approved time that is not marked billable is left out; the bill says so (M141).
    let unmarked: Vec<i64> = others
        .iter()
        .filter(|(_, f)| text(f, "state") == "approved")
        .map(|(_, f)| minutes_of(f))
        .filter(|m| *m > 0)
        .collect();
    let left_out = match unmarked.len() {
        0 => None,
        n => {
            let total = unmarked
                .iter()
                .try_fold(0i64, |a, m| a.checked_add(*m))
                .ok_or("the minutes overflow")?;
            Some((n.to_string(), hours_of(total)?.to_string()))
        }
    };
    let open: Vec<&Fields> = entries
        .iter()
        .map(|(_, f)| f)
        .filter(|f| text(f, "state") != "approved")
        .collect();
    if !open.is_empty() {
        return Err(not_approved(&open, i.agent));
    }
    // An entry of 0 minutes bills nothing; it must not hold up the rest.
    let found = entries.len();
    entries.retain(|(_, f)| minutes_of(f) != 0);
    let empty = found - entries.len();
    if entries.is_empty() {
        return Err(nothing_to_bill(&left_out, &outside, !billed.is_empty()));
    }
    entries.sort_by(|(ia, a), (ib, b)| (text(a, "worked_on"), ia).cmp(&(text(b, "worked_on"), ib)));
    let mut lines: Vec<Line> = Vec::new();
    // Per task: the task's line, by its id, in the order of its first entry.
    let mut of_task: HashMap<String, usize> = HashMap::new();
    for (id, f) in entries {
        let minutes = minutes_of(&f);
        if minutes < 0 {
            return Err(format!(
                "time entry {id} has no positive minutes; correct the time or take Billable off it first"
            ));
        }
        let task = text(&f, "task_id");
        let title = tasks.get(&task).cloned().unwrap_or_default();
        if i.per_task {
            let n = *of_task.entry(task).or_insert_with(|| {
                lines.push(Line {
                    entry_ids: Vec::new(),
                    description: title.clone(),
                    minutes: 0,
                    amount: 0,
                    quantity: 1,
                    unit_price: 0,
                });
                lines.len() - 1
            });
            let l = &mut lines[n];
            l.entry_ids.push(id);
            l.minutes = l
                .minutes
                .checked_add(minutes)
                .ok_or("the minutes overflow")?;
            continue;
        }
        let mut d = format!(
            "{title} {}: {} h",
            text(&f, "worked_on"),
            hours_of(minutes)?
        );
        let note = text(&f, "description");
        if !note.is_empty() {
            d = format!("{d}, {note}");
        }
        lines.push(Line {
            entry_ids: vec![id],
            description: d,
            minutes,
            amount: amount_of(minutes, rate)?,
            quantity: 1,
            unit_price: amount_of(minutes, rate)?,
        });
    }
    if i.whole_hours {
        // One line: every entry is linked, the hours are rounded up to whole hours.
        let total = lines
            .iter()
            .try_fold(0i64, |a, l| a.checked_add(l.minutes))
            .ok_or("the minutes overflow")?;
        let hours = total / 60 + i64::from(total % 60 != 0);
        let text = if i.description.trim().is_empty() {
            format!(
                "Datakonsult - {}, {} till {}",
                text(&project, "name"),
                i.from,
                i.to
            )
        } else {
            i.description.trim().to_string()
        };
        lines = vec![Line {
            entry_ids: lines.into_iter().flat_map(|l| l.entry_ids).collect(),
            description: text,
            minutes: total,
            amount: hours.checked_mul(rate).ok_or("the total overflows")?,
            quantity: hours,
            unit_price: rate,
        }];
    }
    if i.per_task {
        // A task's minutes are priced once: the line is its hours times the rate.
        for l in &mut lines {
            l.amount = amount_of(l.minutes, rate)?;
            l.unit_price = l.amount;
            // The customer reads this line: no words of one language in it.
            l.description = format!("{}: {} h", l.description, hours_of(l.minutes)?);
        }
    }
    let minutes = lines
        .iter()
        .try_fold(0i64, |a, l| a.checked_add(l.minutes))
        .ok_or("the minutes overflow")?;
    let net = lines
        .iter()
        .try_fold(0i64, |a, l| a.checked_add(l.amount))
        .ok_or("the total overflows")?;
    if net <= 0 {
        return Err("the total is zero; nothing to bill".into());
    }
    let currency = if i.currency.is_empty() {
        env.d.currency()
    } else {
        i.currency.clone()
    };
    let mut notes = vec![say(LINE_NOTE, &[])];
    if empty > 0 {
        notes.push(say(EMPTY_NOTE, &[("n", &empty.to_string())]));
    }
    if let Some((n, hours)) = &left_out {
        notes.push(say(UNMARKED_NOTE, &[("n", n), ("hours", hours)]));
    }
    Ok(Planned {
        party_id,
        currency,
        lines,
        minutes,
        net,
        notes,
        dead,
    })
}

/// Why billable time that is not approved stops the run (U225). A draft can be neither approved
/// nor rejected, so drafts and entries that wait for approval are counted apart, the workers who
/// have not submitted are named (not to an agent), and the advice is what works for them. The back
/// office translates these words (serverMessage.ts) and links to the entries.
fn not_approved(open: &[&Fields], agent: bool) -> String {
    let (waiting, drafts): (Vec<&Fields>, Vec<&Fields>) = open
        .iter()
        .copied()
        .partition(|f| text(f, "state") == "submitted");
    let entries = |n: usize| match n {
        1 => "1 billable time entry of this project in the period".to_string(),
        n => format!("{n} billable time entries of this project in the period"),
    };
    let mut parts = Vec::new();
    if !drafts.is_empty() {
        let are = if drafts.len() == 1 { "is" } else { "are" };
        let who = if agent {
            String::new()
        } else {
            workers(&drafts)
        };
        parts.push(format!(
            "{} {are} not submitted yet{who}",
            entries(drafts.len())
        ));
    }
    if !waiting.is_empty() {
        let wait = if waiting.len() == 1 { "waits" } else { "wait" };
        parts.push(if parts.is_empty() {
            format!("{} {wait} for approval", entries(waiting.len()))
        } else {
            format!("{} {wait} for approval", waiting.len())
        });
    }
    let it = if open.len() == 1 { "it" } else { "them" };
    let advice = if drafts.is_empty() {
        format!("approve {it} or take Billable off {it}")
    } else {
        format!("have {it} submitted and approved, or take Billable off {it}")
    };
    format!("{}; {advice} (nothing was written)", parts.join(" and "))
}

/// ` (ann, bob)`: whose entries they are, at most five names; empty when none is known.
fn workers(entries: &[&Fields]) -> String {
    let names: BTreeSet<String> = entries
        .iter()
        .map(|f| text(f, "worker"))
        .filter(|w| !w.is_empty())
        .collect();
    if names.is_empty() {
        return String::new();
    }
    let mut shown: Vec<&str> = names.iter().take(5).map(String::as_str).collect();
    if names.len() > 5 {
        shown.push("…");
    }
    format!(" ({})", shown.join(", "))
}

/// Why there is no bill: the sentence, what the period left out, and where else the project has
/// unbilled, approved time or that all of it is billed (U226). Without a note the words are
/// English, which the back office translates; with one they are in the language of the request, as
/// the note is.
fn nothing_to_bill(
    left_out: &Option<(String, String)>,
    outside: &[(String, Fields)],
    billed: bool,
) -> String {
    let words = |texts: [&str; 7], values: &[(&str, &str)]| match left_out {
        None => say([texts[0]; 7], values),
        Some(_) => say(texts, values),
    };
    let mut days: Vec<String> = outside
        .iter()
        .map(|(_, f)| f)
        .filter(|f| text(f, "state") == "approved" && billable(f) && minutes_of(f) > 0)
        .map(|f| text(f, "worked_on"))
        .collect();
    days.sort_unstable();
    let mut out = words(NOTHING, &[]);
    if let Some((n, hours)) = left_out {
        let note = say(UNMARKED_NOTE, &[("n", n), ("hours", hours)]);
        out = format!("{out} ({note})");
    }
    match (days.first(), days.last()) {
        (Some(from), Some(to)) => {
            format!("{out}; {}", words(ELSEWHERE, &[("from", from), ("to", to)]))
        }
        _ if billed => format!("{out}; {}", words(ALL_BILLED, &[])),
        _ => out,
    }
}

/// Plan, and unless `dry_run` write the draft invoice, its lines and the links as the caller.
pub fn create_invoice(
    env: Env<'_>,
    p: &Principal,
    i: &Input,
    dry_run: bool,
) -> Result<(Planned, Option<String>), String> {
    if dry_run {
        return Ok((plan(env, p, i)?, None));
    }
    // Under the write lock, so that no other run bills the same entries in between.
    env.d.serialized(|| {
        let pl = plan(env, p, i)?;
        let iid = write_invoice(env, p, &pl)?;
        Ok((pl, Some(iid)))
    })?
}

/// Write the draft invoice, its lines and the links of a plan in one transaction, with every check
/// of a create: a refusal leaves nothing behind, and no bulk limit is counted for the program's
/// own lines (they are not an import of the person's).
fn write_invoice(env: Env<'_>, p: &Principal, pl: &Planned) -> Result<String, String> {
    let iid = uuid::Uuid::now_v7().to_string();
    let invoice = json!({"party_id": pl.party_id, "currency": pl.currency});
    let mut records = vec![("invoice", iid.clone(), Value::from_json(&invoice))];
    records.extend(pl.lines.iter().map(|l| {
        let line = json!({"invoice_id": iid, "description": l.description,
            "quantity": l.quantity, "unit_price_minor": l.unit_price});
        (
            "invoice_line",
            uuid::Uuid::now_v7().to_string(),
            Value::from_json(&line),
        )
    }));
    // One link per entry, keyed by the entry: it is written with the invoice, so an entry is never
    // billed twice, and no link ever names an invoice that was not made. The row of an invoice
    // that does not stand is taken over only while it still names it.
    let links: Vec<Op> = pl
        .lines
        .iter()
        .flat_map(|l| &l.entry_ids)
        .map(|entry| {
            let mut f = Fields::new();
            f.insert("entry_id".into(), J::from(entry.as_str()));
            f.insert("invoice_id".into(), J::from(iid.as_str()));
            match pl.dead.get(entry) {
                Some(old) => Op::Patch {
                    model: MODEL.into(),
                    id: entry.clone(),
                    patch: f,
                    expect: vec![("invoice_id".into(), J::from(old.as_str()))],
                },
                None => Op::Insert {
                    model: MODEL.into(),
                    id: entry.clone(),
                    fields: f,
                },
            }
        })
        .collect();
    env.d.create_checked(env.store, p, &records, links)?;
    Ok(iid)
}

pub fn register(d: &Arc<Dispatcher>, store: &Store) {
    let m = module();
    let (weak, st) = (Arc::downgrade(d), store.clone());
    d.register_with_actor(
        &m,
        MODEL,
        "get",
        Box::new(move |input| {
            let entry = match input {
                Value::Map(x) => match x.get("entry").or_else(|| x.get("id")) {
                    Some(Value::Text(t)) => t.to_string(),
                    _ => String::new(),
                },
                _ => String::new(),
            };
            if entry.is_empty() {
                return Err("entry is required: the id of the time entry".into());
            }
            let actor = Actor::from_input(input);
            let d = weak.upgrade().ok_or("the dispatcher is gone")?;
            if !d.record_visible(&st, &actor, "timesheets_entry", &entry) {
                return Err(format!("no timesheets_entry {entry}"));
            }
            // The billing status belongs to the entry. Only the link needs invoice
            // access, otherwise a hidden draft would look like time available to bill.
            let link = links(&*st.backend())?.live.remove(&entry);
            let billed = link.is_some();
            let invoice = link
                .filter(|id| d.record_visible(&st, &actor, "invoice", id))
                .unwrap_or_default();
            Ok(Value::map([
                ("id", Value::text(&entry)),
                ("entry_id", Value::text(&entry)),
                ("billed", Value::Bool(billed)),
                ("invoice_id", Value::text(&invoice)),
            ]))
        }),
    );
    let (weak, st): (Weak<Dispatcher>, Store) = (Arc::downgrade(d), store.clone());
    d.register_with_actor(
        &m,
        MODEL,
        "create_invoice",
        Box::new(move |input| {
            let Value::Map(map) = input else {
                return Err("project is required".into());
            };
            // A value that cannot be read is refused, never replaced by a default.
            let given = |k: &str| !k.starts_with("_actor") && k != "_caller";
            if let Some(k) = map.keys().find(|k| given(k) && !INPUTS.contains(&k.as_str())) {
                return Err(format!("unknown input {k:?}; nothing was billed"));
            }
            let s = |k: &str| match map.get(k) {
                Some(Value::Text(t)) => Ok(t.clone()),
                None | Some(Value::Null) => Ok(String::new()),
                Some(_) => Err(format!("{k} must be text; nothing was billed")),
            };
            let dry = crate::sie::yes_no(map.get("dry_run"), "dry_run")?;
            let a = Actor::from_input(input);
            if a.agent && !dry {
                return Err("an agent may only dry-run the time billing (dry_run=true); ask the person to run it".into());
            }
            let rate = match map.get("hourly_rate_minor") {
                None | Some(Value::Null) => None,
                Some(Value::Int(n)) => Some(*n),
                Some(Value::Text(t)) if t.trim().is_empty() => None,
                Some(Value::Text(t)) if t.trim().parse::<i64>().is_ok() => t.trim().parse().ok(),
                Some(_) => {
                    return Err(
                        "hourly_rate_minor must be a whole number of minor currency units, such as 9550 for 95.50; nothing was billed"
                            .into(),
                    );
                }
            };
            let per = s("per")?;
            let per_task = match per.as_str() {
                "" | "entry" | "hours" => false,
                "task" => true,
                other => {
                    return Err(format!(
                        "per must be entry, task or hours, not {other:?}; nothing was billed"
                    ));
                }
            };
            let groups: Vec<&str> = a.groups.iter().map(String::as_str).collect();
            let p = Principal::user(&a.caller, &groups);
            let d = weak.upgrade().ok_or("the dispatcher is gone")?;
            let inp = Input {
                project: s("project")?,
                customer: s("customer")?,
                from: s("from")?,
                to: s("to")?,
                hourly_rate_minor: rate,
                currency: s("currency")?,
                per_task,
                whole_hours: per == "hours",
                description: s("description")?,
                agent: a.agent,
            };
            let (pl, iid) = create_invoice(Env { d: &d, store: &st }, &p, &inp, dry)?;
            let lines = pl
                .lines
                .iter()
                .map(|l| {
                    Value::map([
                        ("description", Value::text(&l.description)),
                        ("minutes", Value::Int(l.minutes)),
                        ("amount", Value::Int(l.amount)),
                    ])
                })
                .collect();
            let mut out = vec![
                ("ok", Value::Bool(true)),
                ("written", Value::Bool(!dry)),
                (
                    "entries",
                    Value::Int(pl.lines.iter().map(|l| l.entry_ids.len() as i64).sum()),
                ),
                ("minutes", Value::Int(pl.minutes)),
                ("hours", Value::text(&hours_of(pl.minutes)?.to_string())),
                ("net", Value::Int(pl.net)),
                ("lines", Value::List(lines)),
                (
                    "notes",
                    Value::List(pl.notes.iter().map(|s| Value::text(s)).collect()),
                ),
            ];
            if let Some(m) = iid {
                out.push(("invoice_id", Value::text(&m)));
            }
            Ok(Value::Map(out.into_iter().map(|(k, v)| (k.to_string(), v)).collect()))
        }),
    );
    let st = store.clone();
    d.around(
        "projects_task.update",
        Box::new(move |p, input, inner| {
            refuse_move(&*st.backend(), p, input)?;
            inner(input)
        }),
    );
}

/// The time of a task follows it to its project, and with that to a customer and a rate: moving
/// a task with approved time that is not billed takes `timesheets.manager`.
fn refuse_move(b: &dyn Backend, p: &Principal, input: &Value) -> Result<(), String> {
    let Value::Map(m) = input else { return Ok(()) };
    let (Some(Value::Text(id)), Some(project)) = (m.get("id"), m.get("project_id")) else {
        return Ok(());
    };
    let to = match project {
        Value::Text(t) => t.as_str(),
        _ => "",
    };
    let Some(task) = b.get("projects_task", id).map_err(|e| e.to_string())? else {
        return Ok(());
    };
    if text(&task, "project_id") == to || p.allows(MANAGER) {
        return Ok(());
    }
    if has_unbilled_time(b, id)? {
        return Err("this task has approved time that is not billed; only a person who may approve time can move it to another project (nothing was changed)".into());
    }
    Ok(())
}
