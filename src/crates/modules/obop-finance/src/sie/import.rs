//! The import: a SIE 4 file into the `accounting` models.
//!
//! Accounts that do not exist (by code) are created with a type from the same UNVERIFIED table
//! the OAS importer uses (`obop-account-types`), which the person confirms with
//! `--default-account-types` or `--account-types FILE`. Each voucher series becomes a journal
//! (an existing journal with that code is used). Every voucher becomes a draft `accounting_move`
//! with the series and number in `reference` (`A17`); the lines follow. Nothing here posts unless
//! `post` is set, and then it is the real `accounting_move.post`, one voucher at a time in file
//! order, as the caller (a signed-in person with `accounting.approver`).
//!
//! Idempotent: moves and accounts are created with `bulk_create` and a `source` key (the import
//! map), so a second run finds them and creates nothing; a move that has no lines yet (an
//! interrupted run) gets them. A voucher's key names its fiscal year (its day when the file names
//! none), series and number; a voucher without a number is keyed by what it says and gets the next
//! number of its series. A voucher that is found by its key must still be that entry (day and
//! lines). After the run, every voucher and the debit and credit totals per account of the
//! imported moves are compared with the file's, and any difference fails the run.

use super::{APPROVER_GROUP, Env, IMPORT_GROUP, bulk, call, existing, iso, models_of};
use crate::vat_text::{listed, say};
use obop_account_types as types;
use obop_commands::Principal;
use obop_sie::{AccountKind, FiscalYear, SieFile, Voucher};
use serde_json::{Value as J, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;

const BATCH: usize = 1000;

#[derive(Debug, Clone, Default)]
pub struct Options {
    pub dry_run: bool,
    pub post: bool,
    /// Accept the built-in account type table (UNVERIFIED).
    pub default_account_types: bool,
    /// `number,type` lines that override or complete the table.
    pub account_types: Option<String>,
    /// Wait out the bulk rate limit (the CLI); otherwise it is an error and a re-run resumes.
    pub wait_on_rate_limit: bool,
}

#[derive(Debug, Default)]
pub struct Counts {
    pub accounts_new: usize,
    pub accounts_matched: usize,
    pub journals_new: usize,
    pub journals_matched: usize,
    pub vouchers_new: usize,
    pub vouchers_already: usize,
    pub lines_new: usize,
    pub posted: usize,
}

#[derive(Debug, Default)]
pub struct Report {
    pub dry_run: bool,
    pub source_name: String,
    pub counts: Counts,
    account_table: Vec<(u32, String, String)>,
    notes: Vec<String>,
    not_imported: Vec<String>,
    pub problems: Vec<String>,
    pub verified: Option<String>,
}

impl std::fmt::Display for Report {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let c = &self.counts;
        let verb = if self.dry_run {
            "would create"
        } else {
            "created"
        };
        writeln!(
            f,
            "SIE import{}: {}",
            if self.dry_run {
                " (dry run, nothing written)"
            } else {
                ""
            },
            self.source_name
        )?;
        writeln!(f, "\n{verb}:")?;
        writeln!(
            f,
            "  accounts   {} new, {} matched existing (by code)",
            c.accounts_new, c.accounts_matched
        )?;
        writeln!(
            f,
            "  journals   {} new, {} matched existing (by code)",
            c.journals_new, c.journals_matched
        )?;
        writeln!(
            f,
            "  vouchers   {} new draft move(s), {} already imported",
            c.vouchers_new, c.vouchers_already
        )?;
        writeln!(f, "  lines      {} new", c.lines_new)?;
        if !self.dry_run && c.posted > 0 {
            writeln!(f, "  posted     {} move(s), in file order", c.posted)?;
        }
        if !self.account_table.is_empty() {
            writeln!(
                f,
                "\naccount type mapping for new accounts (UNVERIFIED defaults; confirm or override with --account-types FILE):"
            )?;
            for (n, name, ty) in &self.account_table {
                writeln!(f, "  {n:<6} {ty:<24} {name}")?;
            }
        }
        if !self.not_imported.is_empty() {
            writeln!(f, "\nnot imported (counted, never silently dropped):")?;
            for n in &self.not_imported {
                writeln!(f, "  {n}")?;
            }
        }
        if !self.notes.is_empty() {
            writeln!(f, "\nnotes:")?;
            for n in &self.notes {
                writeln!(f, "  {n}")?;
            }
        }
        if let Some(v) = &self.verified {
            writeln!(f, "\nverified: {v}")?;
        }
        if !self.problems.is_empty() {
            writeln!(f, "\nPROBLEMS ({}):", self.problems.len())?;
            for p in self.problems.iter().take(50) {
                writeln!(f, "  {p}")?;
            }
            if self.problems.len() > 50 {
                writeln!(f, "  ... and {} more", self.problems.len() - 50)?;
            }
        }
        Ok(())
    }
}

/// The import-map source system: the company (name and organisation number), so that two
/// companies in one database never share keys.
fn source_system(file: &SieFile) -> String {
    let org = file.company.org_number.as_deref().unwrap_or("");
    let h = Sha256::digest(format!("{}|{org}", file.company.name).as_bytes());
    let hex: String = h.iter().take(8).map(|b| format!("{b:02x}")).collect();
    format!("sie:{hex}")
}

fn reference(v: &Voucher) -> String {
    format!("{}{}", v.series, v.number)
}

/// Debit and credit of a signed amount.
fn split(amount: i64) -> (i64, i64) {
    if amount >= 0 {
        (amount, 0)
    } else {
        (0, -amount)
    }
}

/// The class rule for an account without `#KTYP` (UNVERIFIED): class 1 assets, 2 equity and
/// liabilities, 3 income, 4 to 7 costs, 8 financial items (income to 8399, else cost).
fn kind_letter(a: &obop_sie::Account) -> Option<&'static str> {
    match a.kind {
        Some(AccountKind::Asset) => Some("T"),
        Some(AccountKind::Liability) => Some("S"),
        Some(AccountKind::Cost) => Some("K"),
        Some(AccountKind::Income) => Some("I"),
        None => match a.number {
            1000..=1999 => Some("T"),
            2000..=2999 => Some("S"),
            3000..=3999 => Some("I"),
            4000..=7999 => Some("K"),
            8000..=8399 => Some("I"),
            8400..=8999 => Some("K"),
            _ => None,
        },
    }
}

/// What a file holds that this import does not take.
fn not_imported(file: &SieFile) -> Vec<String> {
    let mut out = Vec::new();
    let years = |l: &[obop_sie::Balance]| l.iter().filter(|b| b.year_index == 0).count();
    if !file.opening.is_empty() {
        out.push(format!(
            "#IB opening balances: {} row(s) of year 0 (obop has no opening balance entry; book one if the books do not start from zero)",
            years(&file.opening)
        ));
    }
    if !file.closing.is_empty() {
        out.push(format!(
            "#UB closing balances: {} row(s) (derived, not checked)",
            years(&file.closing)
        ));
    }
    if !file.results.is_empty() {
        out.push(format!(
            "#RES results: {} row(s) (derived, not stored)",
            years(&file.results)
        ));
    }
    let objects: usize = file
        .vouchers
        .iter()
        .flat_map(|v| &v.lines)
        .filter(|l| !l.objects.is_empty())
        .count();
    if objects > 0 {
        out.push(format!(
            "object tags (#DIM/#OBJEKT lists) on {objects} line(s): dropped"
        ));
    }
    out.push(
        "the previous fiscal years (#RAR -1 ...), #SRU, #VALUTA and #KSUMMA are not read".into(),
    );
    out
}

#[allow(
    clippy::result_large_err,
    reason = "the report is the answer in both cases: a refused run still shows what it found"
)]
pub fn import(env: Env<'_>, p: &Principal, bytes: &[u8], opts: &Options) -> Result<Report, Report> {
    let mut rep = Report {
        dry_run: opts.dry_run,
        ..Report::default()
    };
    let file = match obop_sie::parse(bytes) {
        Ok(f) => f,
        Err(e) => {
            rep.source_name = "(unreadable file)".into();
            rep.problems.push(format!("SIE file refused: {e}"));
            return Err(rep);
        }
    };
    let year = file.years.iter().find(|y| y.index == 0);
    let ytag = year.map_or_else(|| "0".to_string(), |y| y.start.compact());
    rep.source_name = format!("{} (year {ytag})", file.company.name);
    rep.not_imported = not_imported(&file);
    let system = source_system(&file);

    let models = models_of(env, p);
    let mut problems: Vec<String> = Vec::new();
    if ![
        "accounting_account",
        "accounting_journal",
        "accounting_move",
        "accounting_move_line",
    ]
    .iter()
    .all(|m| models.contains(*m))
    {
        problems.push(
            "the accounting package is not installed here (obop modules install-from accounting), or you lack its groups".into(),
        );
        rep.problems = problems;
        return Err(rep);
    }
    if !p.allows(IMPORT_GROUP) {
        problems.push(format!("importing needs the {IMPORT_GROUP} group"));
    }
    if opts.post && !(p.is_person() && p.allows(APPROVER_GROUP)) {
        problems.push(format!(
            "--post runs the real post action, which only a signed-in person with the {APPROVER_GROUP} group may do (not an agent, not a scoped token)"
        ));
    }

    // The file itself.
    let mut seen: HashSet<(&str, &str)> = HashSet::new();
    for v in &file.vouchers {
        if !v.number.is_empty() && !seen.insert((&v.series, &v.number)) {
            problems.push(format!(
                "voucher {} appears twice in the file",
                reference(v)
            ));
        }
        if v.sum_minor() != 0 {
            problems.push(format!("voucher {} does not balance", reference(v)));
        }
    }
    let declared: HashSet<u32> = file.accounts.iter().map(|a| a.number).collect();
    let mut undeclared: Vec<u32> = file
        .vouchers
        .iter()
        .flat_map(|v| v.lines.iter().map(|l| l.account))
        .filter(|a| !declared.contains(a))
        .collect();
    undeclared.sort_unstable();
    undeclared.dedup();
    if !undeclared.is_empty() {
        problems.push(format!(
            "{} account(s) are used by vouchers but have no #KONTO line: {:?}",
            undeclared.len(),
            &undeclared[..undeclared.len().min(8)]
        ));
    }

    // What exists.
    let account_by_code = existing(env, "accounting_account", "code");
    let journal_by_code = existing(env, "accounting_journal", "code");
    let moves = match held(env) {
        Ok(m) => m,
        Err(e) => {
            problems.push(e);
            HashMap::new()
        }
    };

    // Account types.
    let overrides = match &opts.account_types {
        Some(t) => match types::parse_overrides(t) {
            Ok(o) => o,
            Err(e) => {
                problems.push(e);
                BTreeMap::new()
            }
        },
        None => BTreeMap::new(),
    };
    let mut new_accounts: Vec<(&obop_sie::Account, &'static str)> = Vec::new();
    let mut missing_types = Vec::new();
    for a in &file.accounts {
        if account_by_code.contains_key(&a.number.to_string()) {
            rep.counts.accounts_matched += 1;
            continue;
        }
        let ty = overrides.get(&i64::from(a.number)).copied().or_else(|| {
            opts.default_account_types
                .then(|| kind_letter(a).and_then(|k| types::default_type(k, i64::from(a.number))))
                .flatten()
        });
        let shown = ty.map_or_else(
            || {
                kind_letter(a)
                    .and_then(|k| types::default_type(k, i64::from(a.number)))
                    .map_or("(needs a type)".to_string(), |t| {
                        format!("{t} (default, not accepted)")
                    })
            },
            String::from,
        );
        rep.account_table.push((a.number, a.name.clone(), shown));
        match ty {
            Some(t) => new_accounts.push((a, t)),
            None => missing_types.push(a.number),
        }
    }
    rep.counts.accounts_new = new_accounts.len() + missing_types.len();
    if !missing_types.is_empty() {
        problems.push(format!(
            "{} new account(s) have no confirmed type: confirm the table above with --default-account-types, or give --account-types FILE (lines number,type); first: {:?}",
            missing_types.len(),
            &missing_types[..missing_types.len().min(8)]
        ));
    }

    // Journals and vouchers.
    let series: Vec<&str> = file
        .vouchers
        .iter()
        .map(|v| v.series.as_str())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    let new_journals: Vec<&str> = series
        .iter()
        .copied()
        .filter(|s| !journal_by_code.contains_key(*s))
        .collect();
    rep.counts.journals_new = new_journals.len();
    rep.counts.journals_matched = series.len() - new_journals.len();
    let mapped = voucher_map(env, &system);
    let mut vouchers = places(env, &file, year, &moves, &mapped, &mut problems);
    for place in &vouchers {
        match &place.at {
            Some(id) => {
                rep.counts.vouchers_already += 1;
                if moves.get(id).is_some_and(|m| m.lines.is_empty()) {
                    rep.counts.lines_new += place.v.lines.len();
                }
            }
            None => {
                rep.counts.vouchers_new += 1;
                rep.counts.lines_new += place.v.lines.len();
            }
        }
    }
    let unnumbered: Vec<&String> = vouchers
        .iter()
        .filter(|p| p.v.number.is_empty() && p.at.is_none())
        .map(|p| &p.reference)
        .collect();
    if !unnumbered.is_empty() {
        rep.notes.push(say(
            [
                "vouchers without a number get the next number of their series: {list}",
                "Belege ohne Nummer erhalten die nächste Nummer ihrer Serie: {list}",
                "les pièces sans numéro reçoivent le numéro suivant de leur série : {list}",
                "dowody bez numeru otrzymują kolejny numer swojej serii: {list}",
                "numerottomat tositteet saavat sarjansa seuraavan numeron: {list}",
                "verifikationer utan nummer får nästa nummer i sin serie: {list}",
                "los comprobantes sin número reciben el siguiente número de su serie: {list}",
            ],
            &[("list", &listed(unnumbered.iter().copied(), 20))],
        ));
    }
    if file.vouchers.is_empty() {
        rep.notes
            .push("the file has no vouchers: only accounts are imported".into());
    }
    if !problems.is_empty() {
        rep.problems = problems;
        return Err(rep);
    }
    if opts.dry_run {
        return Ok(rep);
    }

    // ---- the run -----------------------------------------------------------------------------
    if let Err(e) = run(
        env,
        p,
        &system,
        &mut vouchers,
        &new_accounts,
        &new_journals,
        opts,
        &mut rep,
    ) {
        rep.problems.push(e);
        return Err(rep);
    }
    match verify(env, &file, &vouchers, opts.post) {
        Ok(s) => rep.verified = Some(s),
        Err(e) => {
            rep.problems.push(e);
            return Err(rep);
        }
    }
    Ok(rep)
}

// ---- which entry a voucher is ------------------------------------------------------------------

/// An entry as obop holds it.
struct Held {
    journal: String,
    reference: String,
    date: String,
    state: String,
    lines: Vec<(String, i64)>,
}

/// A voucher of the file with its place in obop.
struct Place<'f> {
    v: &'f Voucher,
    /// The key in the import map.
    key: String,
    /// Series and number, as the entry carries them.
    reference: String,
    /// The entry that is this voucher already.
    at: Option<String>,
}

/// The entries by id, with their journal's code and their lines by account code.
fn held(env: Env<'_>) -> Result<HashMap<String, Held>, String> {
    let backend = env.store.backend();
    let list = |model: &str| {
        backend
            .list(model)
            .map_err(|e| format!("cannot read {model}: {e}"))
    };
    let text = |f: &obop_storage::Fields, k: &str| {
        f.get(k).and_then(J::as_str).unwrap_or_default().to_string()
    };
    let codes = |model: &str| -> Result<HashMap<String, String>, String> {
        Ok(list(model)?
            .into_iter()
            .map(|(id, f)| (id, text(&f, "code")))
            .collect())
    };
    let journals = codes("accounting_journal")?;
    let accounts = codes("accounting_account")?;
    let mut out: HashMap<String, Held> = list("accounting_move")?
        .into_iter()
        .map(|(id, f)| {
            let entry = Held {
                journal: journals
                    .get(&text(&f, "journal_id"))
                    .cloned()
                    .unwrap_or_default(),
                reference: text(&f, "reference"),
                date: text(&f, "date"),
                state: text(&f, "state"),
                lines: Vec::new(),
            };
            (id, entry)
        })
        .collect();
    for (_, f) in list("accounting_move_line")? {
        if let Some(m) = out.get_mut(&text(&f, "move_id")) {
            let account = accounts
                .get(&text(&f, "account_id"))
                .cloned()
                .unwrap_or_default();
            let n = |k: &str| f.get(k).and_then(J::as_i64).unwrap_or(0);
            m.lines
                .push((account, n("debit").saturating_sub(n("credit"))));
        }
    }
    for m in out.values_mut() {
        m.lines.sort();
    }
    Ok(out)
}

/// The lines of a voucher, in the order two of them are compared in.
fn content(v: &Voucher) -> Vec<(String, i64)> {
    let mut lines: Vec<(String, i64)> = v
        .lines
        .iter()
        .map(|l| (l.account.to_string(), l.amount_minor))
        .collect();
    lines.sort();
    lines
}

/// The entry is this voucher: of the same day and, once it has lines, with the same lines.
fn same(m: &Held, v: &Voucher) -> bool {
    m.date == iso(v.date) && (m.lines.is_empty() || m.lines == content(v))
}

/// Whether the voucher carries no amount: its entry cannot be posted.
fn no_amount(v: &Voucher) -> bool {
    !v.lines.iter().any(|l| l.amount_minor > 0)
}

/// The key of a numbered voucher. Numbers start again every year, so it names the file's year,
/// or the voucher's day when the file names no year.
fn number_key(year: Option<&FiscalYear>, v: &Voucher) -> String {
    let year = year.map_or_else(|| format!("d{}", v.date.compact()), |y| y.start.compact());
    format!("{year}:{}:{}", v.series, v.number)
}

/// The key of a voucher without a number: what it says, and which of several alike it is.
fn blank_key(v: &Voucher, seen: &mut HashMap<String, usize>) -> String {
    let mut all = format!("{}|{}|{}", v.series, v.date.compact(), v.text);
    for l in &v.lines {
        let _ = write!(
            all,
            "|{} {} {}",
            l.account,
            l.amount_minor,
            l.text.as_deref().unwrap_or_default()
        );
    }
    let h = Sha256::digest(all.as_bytes());
    let hex: String = h.iter().take(16).map(|b| format!("{b:02x}")).collect();
    let n = seen.entry(hex.clone()).or_default();
    *n += 1;
    format!("u:{hex}:{n}")
}

/// The days of the year a voucher of this date belongs to: the file's year, else the fiscal
/// year of the books that holds the day, else the calendar year.
fn year_of(env: Env<'_>, year: Option<&FiscalYear>, date: &str) -> (String, String) {
    if let Some(y) = year {
        return (iso(y.start), iso(y.end));
    }
    let known = env
        .store
        .backend()
        .list("accounting_fiscal_year")
        .unwrap_or_default()
        .into_iter()
        .find_map(|(_, f)| {
            let s = |k: &str| f.get(k).and_then(J::as_str).map(String::from);
            let (from, to) = (s("start_on")?, s("end_on")?);
            (from.as_str() <= date && date <= to.as_str()).then_some((from, to))
        });
    let calendar = &date[..date.len().min(4)];
    known.unwrap_or_else(|| (format!("{calendar}-01-01"), format!("{calendar}-12-31")))
}

fn differs(reference: &str) -> String {
    say(
        [
            "voucher {r} is already imported, but its entry differs from the file (date or lines): the file or the entry was changed since. Nothing was imported",
            "Beleg {r} ist bereits importiert, aber seine Buchung weicht von der Datei ab (Datum oder Zeilen): Datei oder Buchung wurden seither geändert. Nichts wurde importiert",
            "la pièce {r} est déjà importée, mais son écriture diffère du fichier (date ou lignes) : le fichier ou l’écriture a été modifié depuis. Rien n’a été importé",
            "dowód {r} jest już zaimportowany, ale jego zapis różni się od pliku (data lub wiersze): plik albo zapis zmieniono od tego czasu. Nic nie zaimportowano",
            "tosite {r} on jo tuotu, mutta sen kirjaus poikkeaa tiedostosta (päivä tai rivit): tiedostoa tai kirjausta on muutettu sen jälkeen. Mitään ei tuotu",
            "verifikation {r} är redan importerad, men bokningen skiljer sig från filen (datum eller rader): filen eller bokningen har ändrats sedan dess. Inget importerades",
            "el comprobante {r} ya está importado, pero su asiento difiere del archivo (fecha o líneas): el archivo o el asiento ha cambiado desde entonces. No se ha importado nada",
        ],
        &[("r", reference)],
    )
}

fn entered(reference: &str, series: &str) -> String {
    say(
        [
            "a move with reference {r} already exists in journal {s} but is not in the import map (an interrupted run of another tool or a hand entry): delete or rename it if it is a draft, or take the voucher out of the file if the posted entry is the same event, then run again",
            "eine Buchung mit der Referenz {r} existiert bereits im Journal {s} und stammt nicht aus diesem Import (abgebrochener Lauf eines anderen Werkzeugs oder Handbuchung): Löschen Sie sie oder benennen Sie sie um, wenn sie ein Entwurf ist, oder entfernen Sie den Beleg aus der Datei, wenn die gebuchte Buchung derselbe Vorgang ist, und starten Sie erneut",
            "une écriture de référence {r} existe déjà dans le journal {s} et ne vient pas de cet import (passage interrompu d’un autre outil ou saisie manuelle) : supprimez-la ou renommez-la si c’est un brouillon, ou retirez la pièce du fichier si l’écriture comptabilisée est le même fait, puis relancez",
            "zapis o odniesieniu {r} już istnieje w dzienniku {s} i nie pochodzi z tego importu (przerwane działanie innego narzędzia lub wpis ręczny): usuń go lub zmień nazwę, jeśli to szkic, albo usuń dowód z pliku, jeśli zaksięgowany zapis to to samo zdarzenie, i uruchom ponownie",
            "kirjaus viitteellä {r} on jo päiväkirjassa {s} eikä se ole peräisin tästä tuonnista (toisen työkalun keskeytynyt ajo tai käsin tehty kirjaus): poista tai nimeä se uudelleen, jos se on luonnos, tai poista tosite tiedostosta, jos kirjattu kirjaus on sama tapahtuma, ja aja uudelleen",
            "en bokning med referensen {r} finns redan i journal {s} och kommer inte från den här importen (avbruten körning av ett annat verktyg eller manuell bokning): ta bort eller byt namn på den om den är ett utkast, eller ta bort verifikationen ur filen om den bokförda bokningen är samma händelse, och kör igen",
            "ya existe un asiento con la referencia {r} en el diario {s} que no procede de esta importación (ejecución interrumpida de otra herramienta o asiento manual): bórrelo o cámbiele el nombre si es un borrador, o quite el comprobante del archivo si el asiento contabilizado es el mismo hecho, y vuelva a ejecutar",
        ],
        &[("r", reference), ("s", series)],
    )
}

/// The highest number in use in each series: of the file's vouchers and of the journal's entries.
fn highest_numbers(file: &SieFile, moves: &HashMap<String, Held>) -> HashMap<String, u64> {
    let of_file = file
        .vouchers
        .iter()
        .map(|v| (v.series.as_str(), v.number.as_str()));
    let of_books = moves.values().filter_map(|m| {
        let number = m.reference.strip_prefix(m.journal.as_str())?;
        Some((m.journal.as_str(), number))
    });
    let mut top: HashMap<String, u64> = HashMap::new();
    for (series, number) in of_file.chain(of_books) {
        if let Ok(n) = number.parse::<u64>() {
            let t = top.entry(series.to_string()).or_default();
            *t = (*t).max(n);
        }
    }
    top
}

/// Every voucher of the file with the entry it is already, or with what it will carry. `mapped`
/// is the import map (key to entry id). What cannot be told apart is refused.
fn places<'f>(
    env: Env<'_>,
    file: &'f SieFile,
    year: Option<&FiscalYear>,
    moves: &HashMap<String, Held>,
    mapped: &HashMap<String, String>,
    problems: &mut Vec<String>,
) -> Vec<Place<'f>> {
    let ours: HashSet<&str> = mapped.values().map(String::as_str).collect();
    // Numbers this import gave to vouchers without one do not stand in a numbered voucher's way.
    let given: HashSet<&str> = mapped
        .iter()
        .filter(|(key, _)| key.starts_with("u:"))
        .map(|(_, id)| id.as_str())
        .collect();
    let mut claimed: HashSet<String> = HashSet::new();
    let mut alike: HashMap<String, usize> = HashMap::new();
    let mut numbers = highest_numbers(file, moves);

    let mut out = Vec::with_capacity(file.vouchers.len());
    for v in &file.vouchers {
        let numbered = !v.number.is_empty();
        let key = if numbered {
            number_key(year, v)
        } else {
            blank_key(v, &mut alike)
        };
        let reference = format!("{}{}", v.series, v.number);
        // The entries of the voucher's journal that carry its series and number.
        let named = |m: &Held| m.journal == v.series && m.reference == reference;
        let at = match mapped.get(&key).filter(|id| moves.contains_key(*id)) {
            Some(id) => {
                if !same(&moves[id], v) {
                    problems.push(differs(&reference));
                }
                Some(id.clone())
            }
            None => {
                // The same voucher under another key: a file that named its year differently,
                // or one imported when a voucher without a number carried its series alone.
                moves
                    .iter()
                    .filter(|(id, m)| {
                        ours.contains(id.as_str())
                            && !claimed.contains(*id)
                            && named(m)
                            && same(m, v)
                    })
                    .map(|(id, _)| id.clone())
                    .min()
            }
        };
        let reference = match &at {
            Some(id) => {
                claimed.insert(id.clone());
                moves[id].reference.clone()
            }
            None if numbered => {
                let (from, to) = year_of(env, year, &iso(v.date));
                let other = moves.iter().find(|(id, m)| {
                    !given.contains(id.as_str())
                        && named(m)
                        && m.state != "cancelled"
                        && from <= m.date
                        && m.date <= to
                });
                match other {
                    Some((id, _)) if ours.contains(id.as_str()) => {
                        problems.push(differs(&reference));
                    }
                    Some(_) => problems.push(entered(&reference, &v.series)),
                    None => {}
                }
                reference
            }
            None => {
                let top = numbers.entry(v.series.clone()).or_default();
                *top += 1;
                format!("{}{top}", v.series)
            }
        };
        out.push(Place {
            v,
            key,
            reference,
            at,
        });
    }
    out
}

/// The import map of this file's company: voucher key to entry id.
fn voucher_map(env: Env<'_>, system: &str) -> HashMap<String, String> {
    let backend = env.store.backend();
    backend
        .list("import_map")
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(_, f)| {
            let s = |k: &str| f.get(k).and_then(J::as_str).unwrap_or_default();
            (s("source_system") == system
                && s("source_table") == "voucher"
                && s("model") == "accounting_move")
                .then(|| (s("source_id").to_string(), s("record").to_string()))
        })
        .collect()
}

#[allow(clippy::too_many_arguments, reason = "one run, one set of inputs")]
fn run(
    env: Env<'_>,
    p: &Principal,
    system: &str,
    vouchers: &mut [Place<'_>],
    new_accounts: &[(&obop_sie::Account, &'static str)],
    new_journals: &[&str],
    opts: &Options,
    rep: &mut Report,
) -> Result<(), String> {
    let wait = opts.wait_on_rate_limit;
    // Accounts.
    for chunk in new_accounts.chunks(BATCH) {
        let rows = chunk
            .iter()
            .map(|(a, ty)| {
                json!({"code": a.number.to_string(),
                       "name": if a.name.is_empty() { a.number.to_string() } else { a.name.clone() },
                       "account_type": ty,
                       "reconcile": matches!(*ty, "asset_receivable" | "liability_payable")})
            })
            .collect();
        let ids = chunk.iter().map(|(a, _)| a.number.to_string()).collect();
        bulk(
            env,
            p,
            "accounting_account",
            rows,
            Some((system, "account", ids)),
            wait,
        )?;
    }
    // Journals.
    for s in new_journals {
        call(
            env,
            p,
            "accounting_journal.create",
            json!({"name": format!("SIE series {s}"), "code": s, "kind": "general", "active": true}),
        )?;
    }
    let account_id = existing(env, "accounting_account", "code");
    let journal_id = existing(env, "accounting_journal", "code");

    // Moves for the vouchers that are no entry yet.
    let todo: Vec<&Place<'_>> = vouchers.iter().filter(|p| p.at.is_none()).collect();
    for chunk in todo.chunks(BATCH) {
        let rows = chunk
            .iter()
            .map(|place| {
                let v = place.v;
                let mut n = v.text.clone();
                if v.number.is_empty() {
                    let _ = write!(
                        n,
                        "\nImported from a SIE voucher of series {} without a number, numbered {}",
                        v.series, place.reference
                    );
                } else {
                    let _ = write!(n, "\nImported from SIE voucher {}", place.reference);
                }
                if let Some(r) = v.registered {
                    let _ = write!(n, ", registered {}", iso(r));
                }
                if let Some(s) = &v.signed {
                    let _ = write!(n, ", signed {s}");
                }
                json!({"journal_id": journal_id[&v.series], "date": iso(v.date),
                       "reference": place.reference, "narration": n.trim_start().to_string()})
            })
            .collect();
        let ids = chunk.iter().map(|p| p.key.clone()).collect();
        bulk(
            env,
            p,
            "accounting_move",
            rows,
            Some((system, "voucher", ids)),
            wait,
        )?;
    }
    rep.counts.posted = 0;
    let made = voucher_map(env, system);
    for place in vouchers.iter_mut().filter(|p| p.at.is_none()) {
        place.at = made.get(&place.key).cloned();
    }

    // Lines for every voucher whose move has none, in groups that keep a voucher together.
    let mut with_lines: HashSet<String> = HashSet::new();
    for (_, f) in env
        .store
        .backend()
        .list("accounting_move_line")
        .unwrap_or_default()
    {
        if let Some(m) = f.get("move_id").and_then(J::as_str) {
            with_lines.insert(m.to_string());
        }
    }
    let mut batch: Vec<J> = Vec::new();
    for place in vouchers.iter() {
        let v = place.v;
        let Some(mid) = &place.at else {
            return Err(format!(
                "voucher {} has no move after its creation",
                place.reference
            ));
        };
        if with_lines.contains(mid) {
            continue;
        }
        if batch.len() + v.lines.len() > BATCH && !batch.is_empty() {
            bulk(
                env,
                p,
                "accounting_move_line",
                std::mem::take(&mut batch),
                None,
                wait,
            )?;
        }
        for l in &v.lines {
            let (debit, credit) = split(l.amount_minor);
            let label = l.text.clone().unwrap_or_else(|| v.text.clone());
            batch.push(
                json!({"move_id": mid, "account_id": account_id[&l.account.to_string()],
                              "label": label, "debit": debit, "credit": credit}),
            );
        }
    }
    if !batch.is_empty() {
        bulk(env, p, "accounting_move_line", batch, None, wait)?;
    }

    post_all(env, p, vouchers, opts, rep)
}

/// Post the drafts in file order. A voucher that was posted or reversed before stays as it is, and
/// one without an amount cannot be posted: its entry is cancelled, so it does not stay an entry
/// that is waiting.
fn post_all(
    env: Env<'_>,
    p: &Principal,
    vouchers: &[Place<'_>],
    opts: &Options,
    rep: &mut Report,
) -> Result<(), String> {
    let backend = env.store.backend();
    let mut drafts = 0usize;
    let (mut empty, mut cancelled): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
    for place in vouchers {
        let mid = place.at.as_deref().unwrap_or_default();
        let state = backend
            .get("accounting_move", mid)
            .ok()
            .flatten()
            .and_then(|f| f.get("state").and_then(J::as_str).map(String::from))
            .unwrap_or_default();
        match state.as_str() {
            "posted" | "reversed" => continue,
            "cancelled" => {
                if !no_amount(place.v) {
                    cancelled.push(place.reference.clone());
                }
                continue;
            }
            _ => {}
        }
        if no_amount(place.v) {
            empty.push(place.reference.clone());
            if opts.post {
                call(env, p, "accounting_move.cancel", json!({"id": mid}))
                    .map_err(|e| format!("{}: {e}", place.reference))?;
            }
        } else if opts.post {
            call(env, p, "accounting_move.post", json!({"id": mid})).map_err(|e| {
                format!(
                    "{}: {e} (nothing after it was posted; fix and run again with --post)",
                    place.reference
                )
            })?;
            rep.counts.posted += 1;
        } else {
            drafts += 1;
        }
    }
    if !empty.is_empty() {
        let texts = if opts.post {
            [
                "vouchers without an amount cannot be posted, so their entries are cancelled (the numbers stay taken): {list}",
                "Belege ohne Betrag können nicht gebucht werden, daher sind ihre Buchungen storniert (die Nummern bleiben vergeben): {list}",
                "les pièces sans montant ne peuvent pas être comptabilisées, leurs écritures sont donc annulées (les numéros restent pris) : {list}",
                "dowodów bez kwoty nie można zaksięgować, więc ich zapisy są anulowane (numery pozostają zajęte): {list}",
                "summattomia tositteita ei voi kirjata, joten niiden kirjaukset on peruttu (numerot pysyvät käytössä): {list}",
                "verifikationer utan belopp kan inte bokföras, så bokningarna är makulerade (numren förblir upptagna): {list}",
                "los comprobantes sin importe no se pueden contabilizar, así que sus asientos se anulan (los números quedan ocupados): {list}",
            ]
        } else {
            [
                "vouchers without an amount cannot be posted: cancel their drafts, or post with --post, which does: {list}",
                "Belege ohne Betrag können nicht gebucht werden: Stornieren Sie ihre Entwürfe oder buchen Sie mit --post, das dies tut: {list}",
                "les pièces sans montant ne peuvent pas être comptabilisées : annulez leurs brouillons, ou comptabilisez avec --post, qui le fait : {list}",
                "dowodów bez kwoty nie można zaksięgować: anuluj ich szkice albo księguj z --post, które to robi: {list}",
                "summattomia tositteita ei voi kirjata: peru niiden luonnokset tai kirjaa valitsimella --post, joka tekee sen: {list}",
                "verifikationer utan belopp kan inte bokföras: makulera utkasten, eller bokför med --post, som gör det: {list}",
                "los comprobantes sin importe no se pueden contabilizar: anule sus borradores, o contabilice con --post, que lo hace: {list}",
            ]
        };
        rep.notes
            .push(say(texts, &[("list", &listed(empty.iter(), 20))]));
    }
    if !cancelled.is_empty() {
        rep.notes.push(say(
            [
                "cancelled here, so not in the books and not posted: {list}",
                "hier storniert, also nicht in den Büchern und nicht gebucht: {list}",
                "annulées ici, donc absentes des comptes et non comptabilisées : {list}",
                "anulowane tutaj, więc nie ma ich w księgach i nie są zaksięgowane: {list}",
                "täällä peruttuja, joten ne eivät ole kirjanpidossa eikä niitä kirjata: {list}",
                "makulerade här, så de finns inte i bokföringen och bokförs inte: {list}",
                "anulados aquí, así que no están en los libros ni se contabilizan: {list}",
            ],
            &[("list", &listed(cancelled.iter(), 20))],
        ));
    }
    if opts.post {
        rep.notes.push(format!(
            "posted {} move(s) with the real post action as {}, in file order; JE numbers follow that order and carry the year of the posting, not of the voucher date",
            rep.counts.posted, p.id
        ));
    } else if drafts > 0 {
        rep.notes.push(format!(
            "{drafts} move(s) are drafts without a JE number (the SIE number is in `reference`); run again with --post as a person with {APPROVER_GROUP} to post them in file order"
        ));
    }
    Ok(())
}

/// Every voucher, and the per account debit and credit totals of the imported moves, against the
/// file's.
fn verify(
    env: Env<'_>,
    file: &SieFile,
    vouchers: &[Place<'_>],
    posted: bool,
) -> Result<String, String> {
    let backend = env.store.backend();
    let want_moves: HashMap<&str, &Place<'_>> = vouchers
        .iter()
        .filter_map(|p| Some((p.at.as_deref()?, p)))
        .collect();
    if want_moves.len() != file.vouchers.len() {
        return Err("verification: not every voucher is an entry of its own".into());
    }
    let code_of: HashMap<String, u32> = backend
        .list("accounting_account")
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter_map(|(id, f)| Some((id, f.get("code")?.as_str()?.parse().ok()?)))
        .collect();
    let mut got: BTreeMap<u32, (i64, i64)> = BTreeMap::new();
    let mut lines = 0usize;
    for (_, f) in backend
        .list("accounting_move_line")
        .map_err(|e| e.to_string())?
    {
        let Some(m) = f.get("move_id").and_then(J::as_str) else {
            continue;
        };
        if !want_moves.contains_key(m) {
            continue;
        }
        lines += 1;
        let acct = f
            .get("account_id")
            .and_then(J::as_str)
            .and_then(|a| code_of.get(a))
            .ok_or("verification: a line is on an account with no numeric code")?;
        let e = got.entry(*acct).or_default();
        e.0 += f.get("debit").and_then(J::as_i64).unwrap_or(0);
        e.1 += f.get("credit").and_then(J::as_i64).unwrap_or(0);
    }
    let mut want: BTreeMap<u32, (i64, i64)> = BTreeMap::new();
    for l in file.vouchers.iter().flat_map(|v| &v.lines) {
        let (d, c) = split(l.amount_minor);
        let e = want.entry(l.account).or_default();
        e.0 += d;
        e.1 += c;
    }
    let want_lines: usize = file.vouchers.iter().map(|v| v.lines.len()).sum();
    let mut diffs = Vec::new();
    if lines != want_lines {
        diffs.push(format!("{lines} line(s) in obop, {want_lines} in the file"));
    }
    for a in want
        .keys()
        .chain(got.keys())
        .collect::<std::collections::BTreeSet<_>>()
    {
        let (w, g) = (want.get(a), got.get(a));
        if w != g {
            diffs.push(format!(
                "account {a}: file {w:?}, obop {g:?} (debit, credit)"
            ));
        }
    }
    let now = held(env)?;
    for place in vouchers {
        let Some(m) = place.at.as_ref().and_then(|id| now.get(id)) else {
            diffs.push(format!("{} has no entry", place.reference));
            continue;
        };
        if m.date != iso(place.v.date) || m.lines != content(place.v) {
            diffs.push(format!("{}: the date or the lines differ", place.reference));
        }
        let settled = match m.state.as_str() {
            "posted" | "reversed" => true,
            "cancelled" => no_amount(place.v),
            _ => false,
        };
        if posted && !settled {
            diffs.push(format!("{} is {}, not posted", place.reference, m.state));
        }
    }
    if !diffs.is_empty() {
        return Err(format!(
            "TRIAL BALANCE DIFFERS from the file ({} difference(s)); first: {}",
            diffs.len(),
            diffs.iter().take(5).cloned().collect::<Vec<_>>().join("; ")
        ));
    }
    let (td, tc) = want
        .values()
        .fold((0i64, 0i64), |a, b| (a.0 + b.0, a.1 + b.1));
    Ok(format!(
        "trial balance equals the file: {} account(s), {} move(s), {lines} line(s), total debit {td} = total credit {tc} (minor units){}",
        want.len(),
        want_moves.len(),
        if posted {
            ", all posted"
        } else {
            ", drafts (not yet posted)"
        }
    ))
}
