//! Erasing a person from a module's own tables (D99 Decision 16, S7).
//!
//! A native module that keeps rows about a person in its own SQL tables says which tables are
//! keyed by a person and how each is erased ([`PersonTable`]). The operator command `obop modules
//! sql erase --subject KEY [--dry-run]` calls [`ModuleSqlPool::erase`], which does the whole
//! erase in ONE transaction on the module pool, for every module that declared tables:
//!
//! - the transaction runs each module's tables as that module's group role (`SET LOCAL ROLE`,
//!   its schema first on the search path, its session settings), so a module's erase reaches its
//!   own schema and nothing else, as every other statement of a module does;
//! - a table with the rule [`EraseRule::Delete`] is erased by obop itself (`DELETE` of the rows
//!   whose key column or columns equal the subject), a table with a hook rule is erased by the
//!   module's own code, which is handed an [`EraseTx`] (a table that must be anonymised in place,
//!   such as an append-only history, is written by the module's own rule);
//! - with `dry_run` the transaction is READ ONLY and is always rolled back, so a dry run cannot
//!   change anything through [`EraseTx`], which refuses statements that end or re-set the
//!   transaction (see below); the counts are of the rows an erase would touch;
//! - when any table of any module fails, the whole transaction is rolled back, nothing of any
//!   module is erased, and the failure names the module and the table.
//!
//! The report holds module, table, rule and a row count, never a value, and never the subject.
//! Nothing here writes the security log: the operator command does that after the transaction,
//! counts only. The core's own records of a person (`party.erase`) are on the instance's own
//! connection and are not part of this transaction: PostgreSQL cannot commit two connections
//! together, and the record says so.
//!
//! A module's code is trusted, as every native module is (D98); the role, the read-only
//! transaction of a dry run and the rollback narrow what a bug can do, they are not a sandbox.
//! [`EraseTx`] refuses a statement that begins with a word that ends or re-sets the transaction
//! (`COMMIT`, `ROLLBACK`, `SAVEPOINT`, `SET`, `RESET` and the like) and fails the erase, so a
//! module that follows the API cannot commit half of an erase or leave a dry run's read-only
//! state. Code that goes round the API (a function that changes a setting, a connection of its
//! own) is not detected.

use crate::modsql::{ModuleSqlPool, Row, ToSql, db_text};
use crate::pgpool::{PR, describe};
use postgres::Client;
use std::sync::Arc;

/// The statement limit of an erase: a table of any size is read or deleted from in one statement,
/// as a backup's read is (`SNAPSHOT_STATEMENT_MS`).
const ERASE_STATEMENT_MS: u64 = 3_600_000;

/// The longest subject: the key of a person is a short text.
pub const MAX_SUBJECT: usize = 256;

/// The longest label of a hook rule, which is shown in the report and the dry run.
const MAX_LABEL: usize = 120;

/// How one table is erased.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum EraseRule {
    /// obop deletes the rows whose key column (or any of the key columns) equals the subject.
    Delete,
    /// The module's own code erases the table (`NativeModule::erase_sql`); the text says in a few
    /// words what the rule does, for the report ("anonymise in place: key replaced by a
    /// pseudonym").
    Hook(&'static str),
}

/// A table of a module's schema that holds rows keyed by a person (D99 Decision 16): its bare
/// name, the columns that carry the person's key, and how it is erased. The columns are the key
/// the subject is compared with; a table keyed by two columns (a pair of people) lists both and
/// a row is erased when either equals the subject.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonTable {
    table: &'static str,
    columns: Vec<&'static str>,
    rule: EraseRule,
}

impl PersonTable {
    /// The rows of `table` whose `columns` hold the subject are deleted by obop. The columns must
    /// be of type text, varchar, char, uuid, smallint, integer or bigint, all of one kind.
    pub fn delete_rows(name: &'static str, columns: &[&'static str]) -> Self {
        Self {
            table: name,
            columns: columns.to_vec(),
            rule: EraseRule::Delete,
        }
    }

    /// `table` is erased by the module's own code, `NativeModule::erase_sql`, for a rule that is
    /// not a plain delete (a history that is anonymised in place, rows that are kept for the
    /// law). `columns` name the key, as for [`PersonTable::delete_rows`], and `rule` says in a few
    /// words what the code does.
    pub fn hook_rows(name: &'static str, columns: &[&'static str], rule: &'static str) -> Self {
        Self {
            table: name,
            columns: columns.to_vec(),
            rule: EraseRule::Hook(rule),
        }
    }

    pub fn table(&self) -> &'static str {
        self.table
    }

    pub fn columns(&self) -> &[&'static str] {
        &self.columns
    }

    pub fn rule(&self) -> &EraseRule {
        &self.rule
    }

    /// The rule as the report says it: `delete`, or the hook's own words.
    pub fn rule_text(&self) -> String {
        match &self.rule {
            EraseRule::Delete => "delete".to_string(),
            EraseRule::Hook(t) => (*t).to_string(),
        }
    }
}

/// Whether a name is one obop may put between double quotes: lowercase letters, digits and
/// underscores, starting with a letter, at most 63 characters (PostgreSQL's limit).
fn plain_name(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 63
        && n.starts_with(|c: char| c.is_ascii_lowercase())
        && n.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// What is wrong with the declaration of one module's person tables, as one line per problem;
/// empty when it holds together. Needs no database.
pub fn declaration_problems(tables: &[PersonTable]) -> Vec<String> {
    let mut out = Vec::new();
    if tables.is_empty() {
        out.push("holds_personal_data() is true, but person_tables() declares no table".into());
    }
    let mut seen: Vec<&str> = Vec::new();
    for t in tables {
        if !plain_name(t.table) {
            out.push(format!(
                "person table {:?}: a table name is lowercase letters, digits and underscores, starting with a letter",
                t.table
            ));
        }
        if seen.contains(&t.table) {
            out.push(format!("person table {}: declared twice", t.table));
        }
        seen.push(t.table);
        if t.columns.is_empty() {
            out.push(format!(
                "person table {}: names no key column, so nothing says which rows are the person's",
                t.table
            ));
        }
        for (i, c) in t.columns.iter().enumerate() {
            if !plain_name(c) {
                out.push(format!(
                    "person table {}: the column {c:?} is not a plain lowercase name",
                    t.table
                ));
            }
            if t.columns[..i].contains(c) {
                out.push(format!("person table {}: column {c} listed twice", t.table));
            }
        }
        if let EraseRule::Hook(label) = &t.rule
            && (label.trim().is_empty()
                || label.chars().count() > MAX_LABEL
                || label.chars().any(char::is_control))
        {
            out.push(format!(
                "person table {}: the hook rule needs a short text (at most {MAX_LABEL} characters, one line) that says what it does",
                t.table
            ));
        }
    }
    out
}

/// Why an erase did not run or was rolled back. Names the module and the table when it knows
/// them; the text is the server's or the module's words and never holds the subject (a text a
/// module's own code makes may, which is why the security log gets the names and not the text).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EraseFailure {
    pub module: Option<String>,
    pub table: Option<String>,
    pub text: String,
}

impl EraseFailure {
    fn new(module: Option<&str>, table: Option<&str>, text: impl Into<String>) -> Self {
        Self {
            module: module.map(String::from),
            table: table.map(String::from),
            text: text.into(),
        }
    }
}

impl std::fmt::Display for EraseFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match (&self.module, &self.table) {
            (Some(m), Some(t)) => write!(f, "module {m}, table {t}: {}", self.text),
            (Some(m), None) => write!(f, "module {m}: {}", self.text),
            _ => f.write_str(&self.text),
        }
    }
}

impl std::error::Error for EraseFailure {}

/// One table's line of a report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EraseLine {
    pub module: String,
    pub table: String,
    /// The rule applied: `delete`, or the hook rule's words.
    pub rule: String,
    /// Rows erased; in a dry run, rows an erase would touch.
    pub rows: u64,
}

/// What an erase did or, for a dry run, would do: a line per table, counts only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EraseReport {
    pub dry_run: bool,
    pub lines: Vec<EraseLine>,
}

impl EraseReport {
    /// Rows in all tables.
    pub fn rows(&self) -> u64 {
        self.lines.iter().map(|l| l.rows).sum()
    }

    /// The modules of the report, in order, each once.
    pub fn modules(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for l in &self.lines {
            if !out.contains(&l.module.as_str()) {
                out.push(&l.module);
            }
        }
        out
    }
}

/// What one module brings to an erase: its id, its declared tables and its own code for the tables
/// with a hook rule. The code is called as `hook(tx, table)` for each such table, in the order of
/// the declaration, and says how many rows it erased (or, in a dry run, would erase).
pub struct ErasePlan<'a> {
    pub module: &'a str,
    pub tables: &'a [PersonTable],
    pub hook: &'a dyn Fn(&mut EraseTx<'_>, &str) -> Result<u64, String>,
}

/// The transaction a module's erase code works in (D99 Decision 16): the module's group role, its
/// schema first on the search path, every statement a `&'static str` with bound parameters as in
/// [`ModuleSql`](crate::modsql::ModuleSql). It is the one transaction of the whole erase: nothing
/// is committed until every module has finished, and a statement that fails fails the erase, even
/// if the module's code goes on after it. In a dry run it is read only.
pub struct EraseTx<'a> {
    client: &'a mut Client,
    subject: &'a str,
    schema: &'a str,
    dry_run: bool,
    failed: bool,
}

impl EraseTx<'_> {
    /// The key of the person being erased, as the operator gave it.
    pub fn subject(&self) -> &str {
        self.subject
    }

    /// Whether this is a dry run: the module counts what it would erase and changes nothing (the
    /// transaction is read only, so the server refuses a write, and a statement that would end or
    /// re-set the transaction is refused by obop).
    pub fn dry_run(&self) -> bool {
        self.dry_run
    }

    /// The module's schema, `mod_<id>`.
    pub fn schema(&self) -> &str {
        self.schema
    }

    /// Run one statement that changes rows and say how many it changed.
    pub fn execute(
        &mut self,
        sql: &'static str,
        params: &[&(dyn ToSql + Sync)],
    ) -> Result<u64, String> {
        self.guard()?;
        self.refuse_control(sql)?;
        match self.client.execute(sql, params) {
            Ok(n) => Ok(n),
            Err(e) => Err(self.fail(&e)),
        }
    }

    /// Run one statement and return its rows.
    pub fn query(
        &mut self,
        sql: &'static str,
        params: &[&(dyn ToSql + Sync)],
    ) -> Result<Vec<Row>, String> {
        self.guard()?;
        self.refuse_control(sql)?;
        match self.client.query(sql, params) {
            Ok(r) => Ok(r),
            Err(e) => Err(self.fail(&e)),
        }
    }

    fn guard(&self) -> Result<(), String> {
        if self.failed {
            Err("an earlier statement of this erase failed: the whole erase is rolled back".into())
        } else {
            Ok(())
        }
    }

    /// A statement that ends the transaction or changes its mode or role is not the module's to
    /// run: the erase is one transaction, and a dry run is read only. The erase fails.
    fn refuse_control(&mut self, sql: &str) -> Result<(), String> {
        match control_word(sql) {
            Some(w) => {
                self.failed = true;
                Err(format!(
                    "the statement begins with {w}, which the erase transaction does not allow a module to run: the whole erase is rolled back"
                ))
            }
            None => Ok(()),
        }
    }

    fn fail(&mut self, e: &postgres::Error) -> String {
        self.failed = true;
        db_text(e)
    }
}

/// The first word of a statement when it is one that ends the transaction or changes its mode,
/// role or settings (the words are compared without case, after blanks and comments).
fn control_word(sql: &str) -> Option<&'static str> {
    const WORDS: [&str; 12] = [
        "COMMIT",
        "END",
        "ROLLBACK",
        "ABORT",
        "BEGIN",
        "START",
        "SAVEPOINT",
        "RELEASE",
        "PREPARE",
        "SET",
        "RESET",
        "DISCARD",
    ];
    let mut rest = sql;
    loop {
        rest = rest.trim_start();
        if let Some(r) = rest.strip_prefix("--") {
            rest = r.split_once('\n').map_or("", |(_, t)| t);
        } else if let Some(r) = rest.strip_prefix("/*") {
            rest = r.split_once("*/").map_or("", |(_, t)| t);
        } else {
            break;
        }
    }
    let word: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphabetic())
        .collect::<String>()
        .to_ascii_uppercase();
    WORDS.iter().copied().find(|w| *w == word)
}

/// What the subject is compared as in a column of a delete rule.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Key {
    Text,
    Uuid,
    Int,
}

impl Key {
    /// The kind of a column type as `regtype` spells it, or `None` for a type a delete rule does
    /// not compare (a hook can).
    fn of(ty: &str) -> Option<Key> {
        match ty {
            "text" | "character varying" | "character" | "name" => Some(Key::Text),
            "uuid" => Some(Key::Uuid),
            "smallint" | "integer" | "bigint" => Some(Key::Int),
            _ => None,
        }
    }

    /// The type the server is asked whether the subject is a value of (`pg_input_is_valid`), or
    /// `None` for text, which every subject is. The server decides, not obop, so every spelling
    /// PostgreSQL reads as that type (a uuid without hyphens or in braces, an integer with blanks
    /// or a plus sign) finds its rows. A subject the server says is not a value of the type is no
    /// row's key: the count is 0 and the cast is never run, so no error text can carry the
    /// subject.
    fn checked_type(self) -> Option<&'static str> {
        match self {
            Key::Text => None,
            Key::Uuid => Some("uuid"),
            Key::Int => Some("bigint"),
        }
    }

    /// The expression that turns the one text parameter into the column's type.
    fn param(self) -> &'static str {
        match self {
            Key::Text => "$1::text",
            Key::Uuid => "$1::text::uuid",
            Key::Int => "$1::text::bigint",
        }
    }
}

fn q(name: &str) -> String {
    format!("\"{name}\"")
}

/// A subject the command can use: a short text with no control character (the server would refuse
/// a NUL, and a line feed would break a line of the report).
pub fn check_subject(subject: &str) -> Result<(), String> {
    if subject.is_empty() {
        return Err("the subject is empty".into());
    }
    if subject.len() > MAX_SUBJECT {
        return Err(format!("the subject is longer than {MAX_SUBJECT} bytes"));
    }
    if subject.chars().any(char::is_control) {
        return Err("the subject holds a control character".into());
    }
    Ok(())
}

/// The declared table as the database has it: a plain table of the schema, with the key columns,
/// and for a delete rule the one kind of key all of them have. Read as the module's group role
/// (the catalogs are readable by everyone).
fn key_of(c: &mut Client, schema: &str, t: &PersonTable) -> Result<Option<Key>, String> {
    let rows = c
        .query(
            "SELECT cl.relkind::text, a.attname::text, a.atttypid::regtype::text \
           FROM pg_class cl \
           JOIN pg_namespace n ON n.oid = cl.relnamespace \
           LEFT JOIN pg_attribute a ON a.attrelid = cl.oid AND a.attnum > 0 AND NOT a.attisdropped \
          WHERE n.nspname = $1::text AND cl.relname = $2::text",
            &[&schema, &t.table],
        )
        .map_err(|e| describe(&e))?;
    if rows.is_empty() {
        return Err(format!(
            "the table {} is declared as holding a person's rows, and the schema {schema} has no such table",
            t.table
        ));
    }
    let kind: String = rows[0].get(0);
    if kind != "r" && kind != "p" {
        return Err(format!("{} is not a table", t.table));
    }
    let have: Vec<(String, String)> = rows
        .iter()
        .filter_map(|r| {
            r.get::<_, Option<String>>(1)
                .map(|n| (n, r.get::<_, String>(2)))
        })
        .collect();
    let mut kinds: Vec<Key> = Vec::new();
    for col in &t.columns {
        let Some((_, ty)) = have.iter().find(|(n, _)| n == col) else {
            return Err(format!("{}: the key column {col} does not exist", t.table));
        };
        if t.rule == EraseRule::Delete {
            match Key::of(ty) {
                Some(k) => kinds.push(k),
                None => {
                    return Err(format!(
                        "{}.{col} is of type {ty}, which a delete rule does not compare (text, varchar, char, uuid and integer types are): erase this table with a hook rule",
                        t.table
                    ));
                }
            }
        }
    }
    if t.rule == EraseRule::Delete {
        if kinds.windows(2).any(|w| w[0] != w[1]) {
            return Err(format!(
                "{}: the key columns are of different kinds (text, uuid, integer): erase this table with a hook rule",
                t.table
            ));
        }
        return Ok(kinds.first().copied());
    }
    Ok(None)
}

/// One module's tables, as the module's group role.
#[allow(clippy::too_many_arguments)]
fn erase_module(
    c: &mut Client,
    plan: &ErasePlan<'_>,
    role: &str,
    schema: &str,
    settings: &str,
    lock_ms: u64,
    subject: &str,
    dry_run: bool,
    lines: &mut Vec<EraseLine>,
) -> Result<(), EraseFailure> {
    let m = plan.module;
    c.batch_execute(&format!(
        "RESET ROLE; SET LOCAL ROLE {}; SET LOCAL search_path = {}, pg_temp; SET LOCAL lock_timeout = {lock_ms}; {settings}",
        q(role),
        q(schema)
    ))
    .map_err(|e| EraseFailure::new(Some(m), None, describe(&e)))?;
    // Every declaration is checked against the database before the first table of this module is
    // read or deleted from, so a module that is not as it declared fails the dry run as well.
    // (A hook rule that has no `erase_sql` fails when its turn comes; the transaction is rolled
    // back, so nothing stays changed.)
    let mut keys = Vec::new();
    for t in plan.tables {
        let k = key_of(c, schema, t).map_err(|e| EraseFailure::new(Some(m), Some(t.table), e))?;
        keys.push(k);
    }
    let mut tx = EraseTx {
        client: c,
        subject,
        schema,
        dry_run,
        failed: false,
    };
    for (t, key) in plan.tables.iter().zip(keys) {
        let rows = match &t.rule {
            EraseRule::Delete => delete_rule(&mut tx, t, key),
            EraseRule::Hook(_) => {
                let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    (plan.hook)(&mut tx, t.table)
                }));
                match run {
                    Ok(r) => r,
                    Err(_) => Err("the module's erase code panicked".into()),
                }
            }
        }
        .map_err(|text| EraseFailure::new(Some(m), Some(t.table), text))?;
        if tx.failed {
            return Err(EraseFailure::new(
                Some(m),
                Some(t.table),
                "a statement of the module's erase code failed and the code went on: the erase is rolled back",
            ));
        }
        lines.push(EraseLine {
            module: m.to_string(),
            table: t.table.to_string(),
            rule: t.rule_text(),
            rows,
        });
    }
    Ok(())
}

/// The rule `Delete`: a count in a dry run, a `DELETE` otherwise. Both read the same rows.
fn delete_rule(tx: &mut EraseTx<'_>, t: &PersonTable, key: Option<Key>) -> Result<u64, String> {
    let Some(key) = key else {
        return Err("no key column".into());
    };
    let subject: &str = tx.subject;
    if let Some(ty) = key.checked_type() {
        match tx.client.query_one(
            "SELECT pg_input_is_valid($1::text, $2::text)",
            &[&subject, &ty],
        ) {
            Ok(r) if r.get::<_, bool>(0) => {}
            Ok(_) => return Ok(0),
            Err(e) => return Err(tx.fail(&e)),
        }
    }
    let cond = t
        .columns
        .iter()
        .map(|c| format!("{} = {}", q(c), key.param()))
        .collect::<Vec<_>>()
        .join(" OR ");
    if tx.dry_run {
        let sql = format!("SELECT count(*)::bigint FROM {} WHERE {cond}", q(t.table));
        match tx.client.query_one(&sql, &[&subject]) {
            Ok(r) => Ok(r.get::<_, i64>(0).max(0) as u64),
            Err(e) => Err(tx.fail(&e)),
        }
    } else {
        let sql = format!("DELETE FROM {} WHERE {cond}", q(t.table));
        match tx.client.execute(&sql, &[&subject]) {
            Ok(n) => Ok(n),
            Err(e) => Err(tx.fail(&e)),
        }
    }
}

impl ModuleSqlPool {
    /// Erase (or, with `dry_run`, count) a person's rows in the declared tables of the modules of
    /// `plan`, all in one transaction (see the module's text). Nothing is changed when this
    /// returns an error. The modules of `plan` must have been named when the pool was opened.
    pub fn erase(
        &self,
        plan: &[ErasePlan<'_>],
        subject: &str,
        dry_run: bool,
    ) -> Result<EraseReport, EraseFailure> {
        check_subject(subject).map_err(|e| EraseFailure::new(None, None, e))?;
        let mut sessions: Vec<(String, String, Arc<str>)> = Vec::new();
        for p in plan {
            sessions.push(self.erase_session(p.module).ok_or_else(|| {
                EraseFailure::new(
                    Some(p.module),
                    None,
                    "the module is not one the module pool was opened for",
                )
            })?);
        }
        let lock_ms = self.lock_timeout_ms();
        let outcome: Result<Result<Vec<EraseLine>, EraseFailure>, String> =
            self.run_batch(|c| -> PR<(Result<Vec<EraseLine>, EraseFailure>, bool)> {
                c.batch_execute(&format!(
                    "SET LOCAL statement_timeout = {ERASE_STATEMENT_MS}; SET LOCAL idle_in_transaction_session_timeout = 600000{}",
                    if dry_run {
                        "; SET TRANSACTION READ ONLY"
                    } else {
                        ""
                    }
                ))?;
                let mut lines = Vec::new();
                for (p, (role, schema, settings)) in plan.iter().zip(&sessions) {
                    if let Err(f) = erase_module(
                        c, p, role, schema, settings, lock_ms, subject, dry_run, &mut lines,
                    ) {
                        // Rolled back: nothing of any module is kept.
                        return Ok((Err(f), false));
                    }
                }
                // A dry run is rolled back whatever happened in it.
                Ok((Ok(lines), !dry_run))
            });
        match outcome {
            Ok(Ok(lines)) => Ok(EraseReport { dry_run, lines }),
            Ok(Err(f)) => Err(f),
            // The connection failed, or the commit did: the transaction was not committed.
            Err(text) => Err(EraseFailure::new(
                None,
                None,
                format!("{text} (nothing was erased)"),
            )),
        }
    }
}
