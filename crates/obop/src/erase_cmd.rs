//! `obop modules sql erase` (D99 Decision 16, S7): erase a person from the SQL tables of the
//! modules of this build that keep rows about people.
//!
//! - `--list` prints what each module declared (tables, key columns, rule) and connects to
//!   nothing.
//! - `--subject KEY --dry-run` counts the rows an erase would touch, in the same one transaction,
//!   read only and rolled back: it changes nothing.
//! - `--subject KEY` erases. Every module in one transaction: when any table fails, nothing of any
//!   module is erased.
//!
//! The command runs on the module pool (`OBOP_MODULE_DATABASE_URL`, as the module login role),
//! which an operator who runs the instance already has; it writes the security log through the
//! instance's own connection (`--db` or `OBOP_DATABASE_URL`), one `module_erase` line per module
//! with counts and never a value or the subject. It does not touch the records obop itself holds
//! about the person (`party.erase`), nor any backup (backups age out with their retention).

use super::{Exit, Opts, fail};
use crate::build::EraseModule;
use crate::ops::{db_url, open_existing, try_record_event};
use obop_storage::moderase::{
    EraseFailure, EraseLine, ErasePlan, EraseReport, EraseTx, check_subject,
};

/// A module's own erase code, as the plan calls it.
type Hook = Box<dyn Fn(&mut EraseTx<'_>, &str) -> Result<u64, String>>;

/// What the command prints at the end of every run, so nobody reads "erased" as more than it is.
const SCOPE: &str = "scope: the tables the modules declared, in the module schemas of this database. Not touched: the records obop itself holds about the person (erase those with their own command, for example party.erase), job rows (a queued payload and the history of its attempts stay in the job queue of the instance) and backups, which age out with their retention (docs/DEPLOY.md, \"Module SQL\")";

/// `obop modules sql erase [--list | --subject KEY [--dry-run]]`.
pub(super) fn modules_sql_erase(
    o: &Opts,
    subject: Option<&str>,
    dry_run: bool,
    list: bool,
) -> Exit {
    o.build
        .check_erase()
        .map_err(|e| fail(&format!("error: {e}")))?;
    let modules = o.build.erase_modules();
    if list {
        if subject.is_some() || dry_run {
            return Err(fail(
                "error: --list prints the declarations and takes no --subject or --dry-run",
            ));
        }
        print_list(&modules);
        return Ok(());
    }
    let Some(subject) = subject else {
        return Err(fail(
            "error: give the key of the person with --subject KEY (obop modules sql erase --subject KEY [--dry-run]), or --list to see what would be touched",
        ));
    };
    check_subject(subject).map_err(|e| fail(&format!("error: --subject: {e}")))?;
    if modules.is_empty() {
        println!(
            "no module of this build keeps a person's rows in SQL tables of its own: nothing to erase"
        );
        println!("{SCOPE}");
        return Ok(());
    }
    let backend = open_existing(&db_url(o.db.as_deref()))?;
    let pool = match o.build.erase_pool(&*backend) {
        Ok(Some((pool, _ids))) => pool,
        Ok(None) => {
            println!("no module of this build has a schema in this database: nothing to erase");
            println!("{SCOPE}");
            return Ok(());
        }
        Err(e) => return Err(fail(&format!("error: {e}"))),
    };
    // A module that is off and was never run has no schema and no role, so the pool was not
    // opened for it and it holds no rows.
    let hooks: Vec<Hook> = modules
        .iter()
        .map(|m| {
            let module = m.module.clone();
            Box::new(move |tx: &mut EraseTx<'_>, table: &str| module.erase_sql(tx, table)) as Hook
        })
        .collect();
    let plans: Vec<ErasePlan<'_>> = modules
        .iter()
        .zip(&hooks)
        .filter(|(m, _)| pool.handle(&m.id).is_some())
        .map(|(m, h)| ErasePlan {
            module: &m.id,
            tables: &m.tables,
            hook: &**h,
        })
        .collect();
    let skipped: Vec<&str> = modules
        .iter()
        .filter(|m| pool.handle(&m.id).is_none())
        .map(|m| m.id.as_str())
        .collect();
    for id in &skipped {
        println!(
            "module {id}: switched off and has no schema in this database, so it holds no rows: skipped"
        );
    }
    match pool.erase(&plans, subject, dry_run) {
        Ok(report) => {
            print_report(&report);
            let logged = log_report(&backend, &report);
            println!("{SCOPE}");
            // The erase is committed before its line is written (two connections cannot commit
            // together), so a log line that is missing is said loudly and the exit status is not
            // success: the operator must record the erase by hand.
            logged.map_err(|e| {
                fail(&format!(
                    "error: {} but its security-log line could not be written: {e}",
                    if dry_run {
                        "the dry run changed nothing,"
                    } else {
                        "the erase above is COMMITTED,"
                    }
                ))
            })
        }
        Err(f) => {
            let logged = log_failure(&backend, &f, dry_run);
            if let Err(e) = logged {
                eprintln!(
                    "warning: the security-log line of this failed run could not be written: {e}"
                );
            }
            Err(fail(&format!(
                "error: the erase was rolled back and nothing was changed: {f}"
            )))
        }
    }
}

fn print_list(modules: &[EraseModule]) {
    if modules.is_empty() {
        println!("no module of this build keeps a person's rows in SQL tables of its own");
        return;
    }
    for m in modules {
        println!("module {}:", m.id);
        for t in &m.tables {
            println!(
                "  {:<32} key {:<40} rule: {}",
                t.table(),
                t.columns().join(", "),
                t.rule_text()
            );
        }
    }
}

fn print_report(r: &EraseReport) {
    println!(
        "{}",
        if r.dry_run {
            "dry run: nothing was changed; an erase would touch"
        } else {
            "erased, in one transaction:"
        }
    );
    for l in &r.lines {
        println!(
            "  {:<24} {:<32} {:>8} row(s)   rule: {}",
            l.module, l.table, l.rows, l.rule
        );
    }
    println!("total {} row(s) in {} table(s)", r.rows(), r.lines.len());
}

/// The lines of one module of a report.
fn of<'a>(r: &'a EraseReport, module: &'a str) -> impl Iterator<Item = &'a EraseLine> {
    r.lines.iter().filter(move |l| l.module == module)
}

/// One `module_erase` line per module: the module, the number of tables and rows, and whether it
/// was a dry run. Counts only: no subject, no table value, no text of a module's own.
fn log_report(
    backend: &std::sync::Arc<dyn obop_storage::Backend>,
    r: &EraseReport,
) -> Result<(), String> {
    let mut first_error = None;
    for m in r.modules() {
        let (tables, rows) = of(r, m).fold((0u64, 0u64), |(t, n), l| (t + 1, n + l.rows));
        let line = try_record_event(
            backend,
            "module_erase",
            &format!(
                "{} module {m}: {rows} row(s) in {tables} table(s)",
                if r.dry_run {
                    "dry run, nothing changed:"
                } else {
                    "erased:"
                }
            ),
        );
        if let Err(e) = line {
            first_error.get_or_insert(e);
        }
    }
    first_error.map_or(Ok(()), Err)
}

/// A failed run, for the log: the names of the module and the table, never the text of the
/// failure (a module's own code may put a value in it).
fn log_failure(
    backend: &std::sync::Arc<dyn obop_storage::Backend>,
    f: &EraseFailure,
    dry: bool,
) -> Result<(), String> {
    try_record_event(
        backend,
        "module_erase",
        &format!(
            "{} failed and rolled back, nothing changed{}{}",
            if dry { "dry run" } else { "erase" },
            f.module
                .as_ref()
                .map(|m| format!(", at module {m}"))
                .unwrap_or_default(),
            f.table
                .as_ref()
                .map(|t| format!(", table {t}"))
                .unwrap_or_default(),
        ),
    )
}
