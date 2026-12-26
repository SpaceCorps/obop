//! The export: posted moves of one year as a SIE 4 file.
//!
//! Moves in state `posted` or `reversed` whose date is in the year are exported (a reversed move
//! was posted; its opposite move is an ordinary posted one, so the sums stay right). Drafts and
//! cancelled moves are not. The year is the `accounting_fiscal_year` that starts in the given
//! calendar year (the one that starts on a given day when several do), or a year of the company's
//! start month when there is none. Opening balances (`#IB`) of the balance sheet accounts are the
//! sums of the posted moves before the year; there is no opening entry model. `#UB` and `#RES`
//! are the sums of those and the vouchers, and the previous year has its records (index -1) when
//! the books have one. An account whose code is not a number cannot be in the file: the export is
//! refused when that would lose a balance.

use super::{EXPORT_GROUP, Env, from_iso, iso, today};
use crate::vat_text::{amount, listed, say};
use obop_commands::Principal;
use obop_sie::{Account, AccountKind, Balance, Company, Date, FiscalYear, Line, SieFile, Voucher};
use serde_json::Value as J;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};

pub struct Exported {
    pub bytes: Vec<u8>,
    pub filename: String,
    pub from: String,
    pub to: String,
    pub accounts: usize,
    pub vouchers: usize,
    pub sha256: String,
    pub notes: Vec<String>,
}

fn kind_of(account_type: &str) -> Option<AccountKind> {
    match account_type {
        t if t.starts_with("asset_") => Some(AccountKind::Asset),
        t if t.starts_with("liability_") || t == "equity" => Some(AccountKind::Liability),
        t if t.starts_with("income") => Some(AccountKind::Income),
        t if t.starts_with("expense") => Some(AccountKind::Cost),
        _ => None,
    }
}

fn text(f: &obop_storage::Fields, k: &str) -> String {
    f.get(k).and_then(J::as_str).unwrap_or_default().to_string()
}

fn money(f: &obop_storage::Fields, k: &str) -> i64 {
    f.get(k).and_then(J::as_i64).unwrap_or(0)
}

/// `A17` into (`A`, `17`): letters, then digits without a leading zero.
fn split_reference(r: &str) -> Option<(String, String)> {
    let at = r.find(|c: char| c.is_ascii_digit())?;
    let (s, n) = r.split_at(at);
    let ok = !s.is_empty()
        && s.chars().all(|c| c.is_ascii_alphabetic())
        && n.chars().all(|c| c.is_ascii_digit())
        && !n.starts_with('0');
    ok.then(|| (s.to_string(), n.to_string()))
}

/// The digits at the end of a move number (`JE/2026/00042` -> `42`).
fn number_tail(n: &str) -> Option<String> {
    let tail: String = n
        .chars()
        .rev()
        .take_while(char::is_ascii_digit)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let t = tail.trim_start_matches('0');
    (!tail.is_empty()).then(|| if t.is_empty() { "0".into() } else { t.into() })
}

/// The year a move number is of (`JE/2026/00042` -> `2026`): the sequence starts again each year.
fn number_year(n: &str) -> Option<u16> {
    n.split('/')
        .rev()
        .skip(1)
        .find(|part| part.len() == 4 && part.chars().all(|c| c.is_ascii_digit()))
        .and_then(|part| part.parse().ok())
}

fn day_before(d: Date) -> Date {
    if d.day > 1 {
        return Date {
            day: d.day - 1,
            ..d
        };
    }
    let (year, month) = match d.month {
        1 => (d.year - 1, 12),
        m => (d.year, m - 1),
    };
    (28..=31)
        .rev()
        .find_map(|day| Date::new(year, month, day))
        .expect("a month has a last day")
}

/// The same day a year earlier (the 29th of February: the 28th).
fn year_earlier(d: Date) -> Date {
    Date::new(d.year - 1, d.month, d.day)
        .or_else(|| Date::new(d.year - 1, d.month, 28))
        .expect("a day of every month")
}

/// The fiscal years of the books: first and last day.
fn fiscal_years(env: Env<'_>) -> Vec<(Date, Date)> {
    let mut years: Vec<(Date, Date)> = env
        .store
        .backend()
        .list("accounting_fiscal_year")
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(_, f)| {
            Some((
                from_iso(&text(&f, "start_on"))?,
                from_iso(&text(&f, "end_on"))?,
            ))
        })
        .collect();
    years.sort();
    years
}

/// `2026-01-01 to 2026-06-30, 2026-07-01 to 2027-06-30`.
fn spans(years: &[(Date, Date)]) -> String {
    years
        .iter()
        .map(|(s, e)| format!("{} - {}", iso(*s), iso(*e)))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The exported year: the fiscal year that starts in the calendar year (on `start_on` when it is
/// given; several may start in one calendar year when the year is changed), else twelve months
/// from the company's start month.
fn year_days(
    env: Env<'_>,
    year: u16,
    start_on: Option<Date>,
    notes: &mut Vec<String>,
) -> Result<(Date, Date), String> {
    let starting: Vec<(Date, Date)> = fiscal_years(env)
        .into_iter()
        .filter(|(s, _)| s.year == year)
        .collect();
    match (start_on, starting.as_slice()) {
        (Some(want), _) => starting
            .iter()
            .copied()
            .find(|(s, _)| *s == want)
            .ok_or_else(|| {
                say(
                    [
                        "no fiscal year starts on {day}; in that calendar year: {years}",
                        "kein Geschäftsjahr beginnt am {day}; in diesem Kalenderjahr: {years}",
                        "aucun exercice ne commence le {day} ; dans cette année civile : {years}",
                        "żaden rok obrotowy nie zaczyna się {day}; w tym roku kalendarzowym: {years}",
                        "mikään tilikausi ei ala {day}; samana kalenterivuonna: {years}",
                        "inget räkenskapsår börjar {day}; under det kalenderåret: {years}",
                        "ningún ejercicio empieza el {day}; en ese año natural: {years}",
                    ],
                    &[("day", &iso(want)), ("years", &spans(&starting))],
                )
            }),
        (None, [one]) => Ok(*one),
        (None, [_, _, ..]) => Err(say(
            [
                "several fiscal years start in {year} ({years}): call sie_exchange.export with start_on, the first day of the one you want",
                "mehrere Geschäftsjahre beginnen {year} ({years}): Rufen Sie sie_exchange.export mit start_on auf, dem ersten Tag des gewünschten",
                "plusieurs exercices commencent en {year} ({years}) : appelez sie_exchange.export avec start_on, le premier jour de celui voulu",
                "w {year} roku zaczyna się kilka lat obrotowych ({years}): wywołaj sie_exchange.export z start_on, pierwszym dniem wybranego",
                "vuonna {year} alkaa useita tilikausia ({years}): kutsu sie_exchange.export parametrilla start_on, halutun tilikauden ensimmäisellä päivällä",
                "flera räkenskapsår börjar {year} ({years}): anropa sie_exchange.export med start_on, första dagen i det du vill ha",
                "varios ejercicios empiezan en {year} ({years}): llame a sie_exchange.export con start_on, el primer día del que quiera",
            ],
            &[("year", &year.to_string()), ("years", &spans(&starting))],
        )),
        (None, []) => {
            let month = env
                .store
                .backend()
                .list("accounting_se_company")
                .ok()
                .and_then(|rows| rows.first().map(|(_, f)| money(f, "fiscal_year_start_month")))
                .and_then(|m| u8::try_from(m).ok())
                .filter(|m| (1..=12).contains(m))
                .unwrap_or(1);
            let start = Date::new(year, month, 1).ok_or("that year cannot be exported")?;
            let next = Date::new(year + 1, month, 1).ok_or("that year cannot be exported")?;
            let end = day_before(next);
            notes.push(say(
                [
                    "no fiscal year record starts in {year}: {from} to {to} was taken",
                    "kein Geschäftsjahr-Datensatz beginnt {year}: {from} bis {to} wurde genommen",
                    "aucun exercice enregistré ne commence en {year} : la période du {from} au {to} a été prise",
                    "żaden zapisany rok obrotowy nie zaczyna się w {year} roku: przyjęto od {from} do {to}",
                    "yksikään tilikausitietue ei ala vuonna {year}: käytettiin jaksoa {from} - {to}",
                    "ingen räkenskapsårspost börjar {year}: {from} till {to} användes",
                    "ningún ejercicio registrado empieza en {year}: se tomó del {from} al {to}",
                ],
                &[
                    ("year", &year.to_string()),
                    ("from", &iso(start)),
                    ("to", &iso(end)),
                ],
            ));
            Ok((start, end))
        }
    }
}

/// One account of the books for the file.
struct Held {
    code: String,
    /// The SIE account number, when the code is one.
    number: Option<u32>,
    kind: AccountKind,
}

/// Sums by account id.
type Sums = BTreeMap<String, i64>;

/// The rows of one year index, of the accounts that have a number and are `sheet` accounts (or
/// profit and loss ones). Zero sums are left out when `zeros` is off.
fn rows(
    sums: &Sums,
    accounts: &HashMap<String, Held>,
    year_index: i32,
    sheet: bool,
    zeros: bool,
) -> Vec<Balance> {
    let mut by_number: BTreeMap<u32, i64> = BTreeMap::new();
    for (id, v) in sums {
        if let Some(a) = accounts.get(id)
            && a.kind.is_balance_sheet() == sheet
            && let Some(n) = a.number
        {
            *by_number.entry(n).or_default() += v;
        }
    }
    by_number
        .into_iter()
        .filter(|(_, v)| zeros || *v != 0)
        .map(|(account, amount_minor)| Balance {
            year_index,
            account,
            amount_minor,
        })
        .collect()
}

/// The codes of the accounts without a number that have a value in `sums`.
fn unnumbered(sums: &[&Sums], accounts: &HashMap<String, Held>) -> Vec<String> {
    let mut codes: Vec<String> = sums
        .iter()
        .flat_map(|s| s.iter())
        .filter(|(_, v)| **v != 0)
        .filter_map(|(id, _)| accounts.get(id))
        .filter(|a| a.number.is_none())
        .map(|a| a.code.clone())
        .collect();
    codes.sort();
    codes.dedup();
    codes
}

/// An entry of the exported year.
struct Entry<'f> {
    date: Date,
    number: String,
    id: String,
    f: &'f obop_storage::Fields,
}

/// The series and number of every entry, in their order. An entry keeps the number it was
/// imported with, or a reference in its own journal's series; else it has its own number, and a
/// number of another year names that year in the series. Only when both are taken is a number
/// made up, and every such one is noted.
fn voucher_numbers(
    entries: &[Entry<'_>],
    journals: &HashMap<String, String>,
    imported: &HashSet<String>,
    notes: &mut Vec<String>,
) -> Vec<(String, String)> {
    let series_of = |e: &Entry<'_>| {
        journals
            .get(&text(e.f, "journal_id"))
            .filter(|c| !c.is_empty())
            .cloned()
            .unwrap_or_else(|| "A".into())
    };
    let mut used: HashSet<(String, String)> = HashSet::new();
    let mut keys: Vec<Option<(String, String)>> = vec![None; entries.len()];
    for (i, e) in entries.iter().enumerate() {
        let brought = split_reference(&text(e.f, "reference"))
            .filter(|(s, _)| imported.contains(&e.id) || *s == series_of(e));
        if let Some(k) = brought
            && used.insert(k.clone())
        {
            keys[i] = Some(k);
        }
    }
    let mut counters: HashMap<String, u64> = HashMap::new();
    let mut other: Vec<String> = Vec::new();
    for (i, e) in entries.iter().enumerate() {
        if keys[i].is_some() {
            continue;
        }
        let journal = series_of(e);
        let year = number_year(&e.number);
        let dated = year.map(|y| format!("{journal}{y}"));
        let tail = number_tail(&e.number);
        let own = tail.iter().flat_map(|n| {
            let late = year.is_some_and(|y| y != e.date.year);
            let plain = (!late).then(|| (journal.clone(), n.clone()));
            plain
                .into_iter()
                .chain(dated.clone().map(|s| (s, n.clone())))
        });
        let mut key = own.into_iter().find(|k| !used.contains(k));
        if key.is_none() {
            let c = counters.entry(journal.clone()).or_insert(0);
            loop {
                *c += 1;
                let k = (journal.clone(), c.to_string());
                if !used.contains(&k) {
                    key = Some(k);
                    break;
                }
            }
        }
        let key = key.expect("a key was chosen");
        if tail.as_ref() != Some(&key.1) || key.0 != journal {
            let entry = if e.number.is_empty() {
                &e.id
            } else {
                &e.number
            };
            other.push(format!("{} {} = {entry}", key.0, key.1));
        }
        used.insert(key.clone());
        keys[i] = Some(key);
    }
    if !other.is_empty() {
        notes.push(say(
            [
                "vouchers whose number in the file is not their entry's own: {list}",
                "Belege, deren Nummer in der Datei nicht die eigene ihrer Buchung ist: {list}",
                "pièces dont le numéro dans le fichier n’est pas celui de leur écriture : {list}",
                "dowody, których numer w pliku nie jest własnym numerem zapisu: {list}",
                "tositteet, joiden numero tiedostossa ei ole kirjauksen oma: {list}",
                "verifikationer vars nummer i filen inte är bokningens eget: {list}",
                "comprobantes cuyo número en el archivo no es el propio de su asiento: {list}",
            ],
            &[("list", &listed(other.iter(), 20))],
        ));
    }
    keys.into_iter()
        .map(|k| k.expect("every entry has a number"))
        .collect()
}

pub fn export(env: Env<'_>, p: &Principal, year: u16) -> Result<Exported, String> {
    export_from(env, p, year, None)
}

/// [`export`] of the fiscal year that starts on `start_on` (`YYYY-MM-DD`), for a calendar year
/// in which more than one starts.
pub fn export_from(
    env: Env<'_>,
    p: &Principal,
    year: u16,
    start_on: Option<&str>,
) -> Result<Exported, String> {
    if !p.allows(EXPORT_GROUP) {
        return Err(format!(
            "exporting the books needs the {EXPORT_GROUP} group (an agent needs it in its scopes)"
        ));
    }
    let b = env.store.backend();
    let list = |model: &str| -> Result<Vec<(String, obop_storage::Fields)>, String> {
        b.list(model)
            .map_err(|e| format!("cannot read {model}: {e}"))
    };
    let accounts = list("accounting_account").map_err(|e| {
        format!("{e} (is the accounting package installed? obop modules install-from accounting)")
    })?;
    let mut notes = Vec::new();

    // The year.
    let start_on = start_on
        .map(|d| from_iso(d).ok_or("start_on is a day, YYYY-MM-DD"))
        .transpose()?;
    let (start, end) = year_days(env, year, start_on, &mut notes)?;

    // Accounts: numeric codes only go into the file.
    let by_id: HashMap<String, Held> = accounts
        .iter()
        .map(|(id, f)| {
            let code = text(f, "code");
            let account = Held {
                number: code.parse::<u32>().ok(),
                code,
                kind: kind_of(&text(f, "account_type")).unwrap_or(AccountKind::Asset),
            };
            (id.clone(), account)
        })
        .collect();
    let mut sie_accounts: Vec<Account> = accounts
        .iter()
        .filter_map(|(id, f)| {
            let a = &by_id[id];
            Some(Account {
                number: a.number?,
                name: text(f, "name"),
                kind: Some(a.kind),
            })
        })
        .collect();

    // The posted moves: of the year, before it, and the previous year of the books.
    let moves = list("accounting_move")?;
    let in_ledger =
        |f: &obop_storage::Fields| matches!(text(f, "state").as_str(), "posted" | "reversed");
    let mut dates: HashMap<&str, Date> = HashMap::new();
    let mut entries: Vec<Entry<'_>> = Vec::new();
    for (id, f) in &moves {
        if !in_ledger(f) {
            continue;
        }
        let Some(d) = from_iso(&text(f, "date")) else {
            return Err(format!("move {id} has no valid date"));
        };
        dates.insert(id.as_str(), d);
        if start <= d && d <= end {
            entries.push(Entry {
                date: d,
                number: text(f, "number"),
                id: id.clone(),
                f,
            });
        }
    }
    entries.sort_by(|a, b| (a.date, &a.number, &a.id).cmp(&(b.date, &b.number, &b.id)));
    let previous = fiscal_years(env)
        .into_iter()
        .find(|(_, e)| *e == day_before(start))
        .or_else(|| {
            dates
                .values()
                .any(|d| *d < start)
                .then(|| (year_earlier(start), day_before(start)))
        });

    // Lines, in creation order (the ids are time ordered).
    let mut lines: Vec<(String, obop_storage::Fields)> = list("accounting_move_line")?;
    lines.sort_by(|a, b| a.0.cmp(&b.0));
    let in_year: HashSet<&str> = entries.iter().map(|m| m.id.as_str()).collect();
    let mut per_move: HashMap<&str, Vec<&obop_storage::Fields>> = HashMap::new();
    let (mut before, mut in_the_year) = (Sums::new(), Sums::new());
    let (mut before_previous, mut in_previous) = (Sums::new(), Sums::new());
    let mut unknown_account = HashSet::new();
    for (_, f) in &lines {
        let Some(m) = f.get("move_id").and_then(J::as_str) else {
            continue;
        };
        let Some(date) = dates.get(m).copied() else {
            continue;
        };
        let acct = f.get("account_id").and_then(J::as_str).unwrap_or_default();
        let value = money(f, "debit") - money(f, "credit");
        let add = |sums: &mut Sums| *sums.entry(acct.to_string()).or_default() += value;
        if in_year.contains(m) {
            if by_id.get(acct).is_none_or(|a| a.number.is_none()) {
                unknown_account.insert(acct.to_string());
            }
            per_move.entry(m).or_default().push(f);
            add(&mut in_the_year);
        } else if date < start {
            add(&mut before);
            if let Some((first, _)) = previous {
                if date < first {
                    add(&mut before_previous);
                } else {
                    add(&mut in_previous);
                }
            }
        }
    }
    if !unknown_account.is_empty() {
        let names: Vec<String> = unknown_account
            .iter()
            .map(|id| by_id.get(id).map_or_else(|| id.clone(), |a| a.code.clone()))
            .collect();
        return Err(format!(
            "{} exported line(s) are on an account whose code is not a number ({}): SIE accounts are numbers",
            unknown_account.len(),
            names.join(", ")
        ));
    }
    // Opening balances are of the balance sheet accounts; one with a value cannot be left out.
    let sheet = |sums: &Sums| -> Sums {
        sums.iter()
            .filter(|(id, _)| by_id.get(*id).is_some_and(|a| a.kind.is_balance_sheet()))
            .map(|(id, v)| (id.clone(), *v))
            .collect()
    };
    let opening = sheet(&before);
    let lost = unnumbered(&[&opening], &by_id);
    if !lost.is_empty() {
        return Err(say(
            [
                "account(s) {list} hold a balance from before {from}, and SIE account numbers are numbers: give them numbers or move the balance to numbered accounts, then export again",
                "Konto/Konten {list} haben einen Saldo von vor dem {from}, und SIE-Kontonummern sind Zahlen: Geben Sie ihnen Nummern oder buchen Sie den Saldo auf nummerierte Konten um und exportieren Sie erneut",
                "le ou les comptes {list} ont un solde d’avant le {from}, et les numéros de compte SIE sont des nombres : donnez-leur des numéros ou virez le solde sur des comptes numérotés, puis exportez à nouveau",
                "konta {list} mają saldo sprzed {from}, a numery kont SIE to liczby: nadaj im numery albo przenieś saldo na konta numerowane i wyeksportuj ponownie",
                "tileillä {list} on saldo ajalta ennen {from}, ja SIE-tilinumerot ovat numeroita: anna niille numerot tai siirrä saldo numeroiduille tileille ja vie uudelleen",
                "kontot {list} har ett saldo från före {from}, och SIE-kontonummer är tal: ge dem nummer eller flytta saldot till numrerade konton och exportera igen",
                "la(s) cuenta(s) {list} tienen saldo anterior al {from}, y los números de cuenta SIE son números: póngales números o traspase el saldo a cuentas numeradas y vuelva a exportar",
            ],
            &[("list", &lost.join(", ")), ("from", &iso(start))],
        ));
    }
    let skipped = accounts.len() - sie_accounts.len();
    if skipped > 0 {
        notes.push(format!(
            "{skipped} account(s) with a non-numeric code are not in the file (no line of the year uses them)"
        ));
    }
    let total: i64 = opening.values().sum();
    if total != 0 {
        notes.push(say(
            [
                "the opening balances add up to {sum}, not to zero: the result of earlier years is not booked to equity",
                "die Eröffnungssalden ergeben {sum} statt null: Das Ergebnis früherer Jahre ist nicht ins Eigenkapital gebucht",
                "les soldes d’ouverture totalisent {sum} au lieu de zéro : le résultat des exercices antérieurs n’est pas viré aux capitaux propres",
                "salda otwarcia sumują się do {sum}, a nie do zera: wynik wcześniejszych lat nie jest przeksięgowany na kapitał",
                "alkusaldojen summa on {sum} eikä nolla: aiempien vuosien tulosta ei ole kirjattu omaan pääomaan",
                "de ingående balanserna summerar till {sum} i stället för noll: tidigare års resultat är inte bokfört mot eget kapital",
                "los saldos de apertura suman {sum} y no cero: el resultado de ejercicios anteriores no está traspasado al patrimonio",
            ],
            &[("sum", &amount(total))],
        ));
    }

    // Journals for the series, and the entries that came from an import with their number.
    let journal_code: HashMap<String, String> = list("accounting_journal")?
        .into_iter()
        .map(|(id, f)| (id, text(&f, "code")))
        .collect();
    let imported: HashSet<String> = list("import_map")
        .unwrap_or_default()
        .into_iter()
        .filter(|(_, f)| {
            text(f, "model") == "accounting_move" && text(f, "source_table") == "voucher"
        })
        .map(|(_, f)| text(&f, "record"))
        .collect();

    // Vouchers.
    let numbers = voucher_numbers(&entries, &journal_code, &imported, &mut notes);
    let mut vouchers = Vec::new();
    for (e, (series, num)) in entries.iter().zip(numbers) {
        let narration = text(e.f, "narration");
        let title = narration
            .lines()
            .next()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map_or_else(|| text(e.f, "reference"), String::from);
        let mut vlines = Vec::new();
        for l in per_move.get(e.id.as_str()).map_or(&[][..], Vec::as_slice) {
            let account = l.get("account_id").and_then(J::as_str).unwrap_or_default();
            let n = by_id[account].number.expect("checked above");
            let label = text(l, "label");
            vlines.push(Line::new(
                n,
                money(l, "debit") - money(l, "credit"),
                (!label.is_empty()).then_some(label.as_str()),
            ));
        }
        vouchers.push(Voucher {
            series,
            number: num,
            date: e.date,
            text: title,
            registered: None,
            signed: None,
            lines: vlines,
        });
    }

    // The company.
    let mut company = Company {
        name: String::new(),
        org_number: None,
    };
    if let Ok(rows) = b.list("accounting_se_company")
        && let Some((_, f)) = rows.first()
    {
        company.name = text(f, "name");
        let org = text(f, "org_number");
        company.org_number = (!org.is_empty()).then_some(org);
    }
    if company.name.is_empty() {
        company.name = "Unnamed company".into();
        notes.push(
            "no company record (accounting_se_company): the file says `Unnamed company` and has no #ORGNR"
                .into(),
        );
    }

    let mut file = SieFile::new(&company.name, start, end);
    file.generated = today();
    file.company = company;
    file.years = vec![FiscalYear {
        index: 0,
        start,
        end,
    }];
    sie_accounts.sort_by_key(|a| a.number);
    file.accounts = sie_accounts;
    file.opening = rows(&opening, &by_id, 0, true, false);
    if let Some((first, last)) = previous {
        file.years.push(FiscalYear {
            index: -1,
            start: first,
            end: last,
        });
        // Explicit closing and result records replace the derived ones, so both years are here.
        let mut closing = before.clone();
        for (id, v) in &in_the_year {
            *closing.entry(id.clone()).or_default() += v;
        }
        file.closing = rows(&closing, &by_id, 0, true, true);
        file.closing.extend(rows(&before, &by_id, -1, true, false));
        file.results = rows(&in_the_year, &by_id, 0, false, true);
        file.results
            .extend(rows(&in_previous, &by_id, -1, false, false));
        let earlier = sheet(&before_previous);
        file.opening.extend(rows(&earlier, &by_id, -1, true, false));
        let left = unnumbered(&[&earlier, &in_previous], &by_id);
        if !left.is_empty() {
            notes.push(say(
                [
                    "the previous year's figures of account(s) {list} are not in the file (their codes are not numbers)",
                    "die Vorjahreszahlen von Konto/Konten {list} stehen nicht in der Datei (ihre Codes sind keine Zahlen)",
                    "les chiffres de l’exercice précédent des comptes {list} ne sont pas dans le fichier (leurs codes ne sont pas des nombres)",
                    "dane z poprzedniego roku dla kont {list} nie są w pliku (ich kody nie są liczbami)",
                    "tilien {list} edellisen vuoden luvut eivät ole tiedostossa (niiden koodit eivät ole numeroita)",
                    "föregående års siffror för kontot/kontona {list} finns inte i filen (koderna är inte tal)",
                    "las cifras del ejercicio anterior de la(s) cuenta(s) {list} no están en el archivo (sus códigos no son números)",
                ],
                &[("list", &left.join(", "))],
            ));
        }
    }
    file.vouchers = vouchers;
    let bytes = obop_sie::export(&file);
    let sha256 = Sha256::digest(&bytes)
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect();
    Ok(Exported {
        filename: format!("{year}.se"),
        from: super::iso(start),
        to: super::iso(end),
        accounts: file.accounts.len(),
        vouchers: file.vouchers.len(),
        sha256,
        notes,
        bytes,
    })
}
