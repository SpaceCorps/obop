//! The lint of a native module's SQL migration steps (D99, S2).
//!
//! A step is SQL text that the owner role runs against the module's schema `mod_<id>`. The module
//! role of S1 cannot create anything and cannot read obop's tables, but the owner role can do both,
//! so the text of a step is read before it is stored or run. The lint refuses, with the line and
//! the rule:
//!
//! - **dynamic SQL**: `DO`, a top-level `EXECUTE`, and `EXECUTE` in a function body unless it is
//!   `EXECUTE format('literal', ...)` whose literal has only `%I`, `%L` and `%%` in it;
//! - **`SECURITY DEFINER`**: a function that would run with the owner's rights (`SECURITY INVOKER`
//!   is the default and is allowed);
//! - **anything outside the module's schema**: a statement without `{schema}`, a name qualified
//!   with `public`, `pg_catalog`, `information_schema`, another `mod_*` schema or any schema but
//!   `{schema}` where a relation is meant, a name that starts with `obop` or `pg_`, `dblink`,
//!   large-object and file functions, `OWNER TO`, `SET SCHEMA`, `TABLESPACE`;
//! - **grants and role changes**: `GRANT`, `REVOKE`, `CREATE ROLE`, `ALTER ROLE`, `SET ROLE`,
//!   `RESET ROLE`, `SET SESSION AUTHORIZATION`, `set_config`, `ALTER DEFAULT PRIVILEGES`. The
//!   platform makes the grants (`obop modules sql provision` and the runner of the step);
//! - **`COPY`**, in any form (`COPY ... PROGRAM` runs a command, `COPY ... FROM 'file'` reads the
//!   server's files);
//! - every function (`CREATE FUNCTION`, `CREATE PROCEDURE`) without `SET search_path = {schema},
//!   pg_temp`, and every language but `plpgsql` and `sql`;
//! - every statement kind that is not on the list below (`SELECT` is not on it: a step changes
//!   things, and a query that changes something is an `INSERT`, `UPDATE` or `DELETE`).
//!
//! What it allows: `CREATE` of a table, index, view, materialized view, sequence, trigger,
//! function, procedure or type; `ALTER` of a table, index or sequence; `DROP` of those and of
//! views and types; `INSERT`, `UPDATE`, `DELETE`, `WITH`, `COMMENT`, `ANALYZE`, `REFRESH
//! MATERIALIZED VIEW` and `REINDEX`.
//!
//! Where the text is `{schema}`, the runner puts the schema's name. Only that placeholder exists.
//!
//! **What this is not.** It is a guard against a mistake and against a copy-paste from a source
//! that was not written for obop, read by a person in review too. The native module is trusted
//! code (D98): it can run anything on its own connection. What the roles hold for a statement that
//! gets past the lint is the module role of S1 (it cannot read obop's records) and the rule that
//! the runner runs only what the lint passed. The lint reads tokens, not the parse tree: a
//! determined author can get around the name rules (an alias that is also a schema name), which is
//! why the rules about the roles do not depend on it.

use crate::ddl;

/// How a step runs (D99 Decision 8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SqlKind {
    /// All statements and the ledger row in one transaction.
    Sql,
    /// One statement per transaction, a `partial` ledger row first, resumable. For `CREATE INDEX
    /// CONCURRENTLY` and a backfill in pieces. Every statement must be safe to run again.
    SqlConcurrent,
}

impl SqlKind {
    pub fn as_str(self) -> &'static str {
        match self {
            SqlKind::Sql => "sql",
            SqlKind::SqlConcurrent => "sql_concurrent",
        }
    }
}

/// One thing the lint refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// The statement, counted from 1 (0: the text as a whole).
    pub statement: usize,
    /// The line of the text, counted from 1.
    pub line: usize,
    /// A short stable name of the rule: `dynamic-sql`, `security-definer`, `outside-schema`,
    /// `grant`, `role-change`, `copy`, `placeholder`, `search-path`, `language`, `statement-kind`,
    /// `concurrently`, `rerunnable`, `unpriced`, `syntax`.
    pub rule: &'static str,
    pub message: String,
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "line {} [{}]: {}", self.line, self.rule, self.message)
    }
}

/// A statement that passed: its text with `{schema}` still in it, where it starts, and what it
/// costs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Statement {
    pub text: String,
    pub line: usize,
    pub class: ddl::Class,
}

// ---- tokens ----------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
enum T {
    /// A bare word, lower-cased.
    Word(String),
    /// A quoted name, as written.
    Ident(String),
    /// A string literal's content.
    Str(String),
    /// A dollar-quoted body's content.
    Body(String),
    Num,
    Sym(char),
    /// `{schema}`.
    Schema,
}

#[derive(Debug, Clone)]
struct Tok {
    t: T,
    line: usize,
    start: usize,
    end: usize,
}

fn tokenize(sql: &str) -> Result<Vec<Tok>, (usize, String)> {
    let b: Vec<(usize, char)> = sql.char_indices().collect();
    let at_end = |i: usize| b.get(i).map_or(sql.len(), |x| x.0);
    let mut out: Vec<Tok> = Vec::new();
    let mut i = 0;
    let mut line = 1;
    let push = |out: &mut Vec<Tok>, t: T, line: usize, s: usize, e: usize| {
        out.push(Tok {
            t,
            line,
            start: s,
            end: e,
        })
    };
    while i < b.len() {
        let (pos, c) = b[i];
        if c == '\n' {
            line += 1;
            i += 1;
        } else if c.is_whitespace() {
            i += 1;
        } else if c == '-' && b.get(i + 1).map(|x| x.1) == Some('-') {
            while i < b.len() && b[i].1 != '\n' {
                i += 1;
            }
        } else if c == '/' && b.get(i + 1).map(|x| x.1) == Some('*') {
            let start_line = line;
            let mut depth = 1;
            i += 2;
            while depth > 0 {
                match (b.get(i).map(|x| x.1), b.get(i + 1).map(|x| x.1)) {
                    (Some('/'), Some('*')) => {
                        depth += 1;
                        i += 2;
                    }
                    (Some('*'), Some('/')) => {
                        depth -= 1;
                        i += 2;
                    }
                    (Some('\n'), _) => {
                        line += 1;
                        i += 1;
                    }
                    (Some(_), _) => i += 1,
                    (None, _) => return Err((start_line, "a comment is not closed".into())),
                }
            }
        } else if c == '\'' {
            let start_line = line;
            // `E'...'` lets a backslash escape the quote.
            let escapes =
                matches!(out.last(), Some(Tok{t: T::Word(w), end, ..}) if w == "e" && *end == pos);
            let mut s = String::new();
            let first = if escapes {
                out.pop().map_or(pos, |t| t.start)
            } else {
                pos
            };
            i += 1;
            loop {
                match b.get(i).map(|x| x.1) {
                    None => return Err((start_line, "a string literal is not closed".into())),
                    Some('\\') if escapes => {
                        s.push('\\');
                        if let Some(n) = b.get(i + 1) {
                            s.push(n.1);
                        }
                        i += 2;
                    }
                    Some('\'') if b.get(i + 1).map(|x| x.1) == Some('\'') => {
                        s.push('\'');
                        i += 2;
                    }
                    Some('\'') => {
                        i += 1;
                        break;
                    }
                    Some(ch) => {
                        if ch == '\n' {
                            line += 1;
                        }
                        s.push(ch);
                        i += 1;
                    }
                }
            }
            push(&mut out, T::Str(s), start_line, first, at_end(i));
        } else if c == '"' {
            let mut name = String::new();
            i += 1;
            loop {
                match b.get(i).map(|x| x.1) {
                    None => return Err((line, "a quoted name is not closed".into())),
                    Some('"') if b.get(i + 1).map(|x| x.1) == Some('"') => {
                        name.push('"');
                        i += 2;
                    }
                    Some('"') => {
                        i += 1;
                        break;
                    }
                    Some(ch) => {
                        name.push(ch);
                        i += 1;
                    }
                }
            }
            push(&mut out, T::Ident(name), line, pos, at_end(i));
        } else if c == '$' && b.get(i + 1).is_some_and(|d| d.1.is_ascii_digit()) {
            i += 1;
            while i < b.len() && b[i].1.is_ascii_digit() {
                i += 1;
            }
            push(&mut out, T::Num, line, pos, at_end(i));
        } else if c == '$' {
            let mut j = i + 1;
            while j < b.len() && (b[j].1.is_alphanumeric() || b[j].1 == '_') {
                j += 1;
            }
            if b.get(j).map(|x| x.1) != Some('$') {
                push(&mut out, T::Sym('$'), line, pos, at_end(i + 1));
                i += 1;
                continue;
            }
            let tag_end = at_end(j + 1);
            let tag = &sql[pos..tag_end];
            let rest = &sql[tag_end..];
            let Some(found) = rest.find(tag) else {
                return Err((line, "a dollar-quoted body is not closed".into()));
            };
            let body = &rest[..found];
            let start_line = line;
            line += body.matches('\n').count();
            let stop = tag_end + found + tag.len();
            while i < b.len() && b[i].0 < stop {
                i += 1;
            }
            push(&mut out, T::Body(body.to_string()), start_line, pos, stop);
        } else if c == '{' && sql[pos..].starts_with("{schema}") {
            i += "{schema}".len();
            push(&mut out, T::Schema, line, pos, pos + "{schema}".len());
        } else if c.is_alphabetic() || c == '_' {
            while i < b.len() && (b[i].1.is_alphanumeric() || b[i].1 == '_' || b[i].1 == '$') {
                i += 1;
            }
            let w = sql[pos..at_end(i)].to_lowercase();
            push(&mut out, T::Word(w), line, pos, at_end(i));
        } else if c.is_ascii_digit() {
            while i < b.len() && (b[i].1.is_alphanumeric() || b[i].1 == '.' || b[i].1 == '_') {
                i += 1;
            }
            push(&mut out, T::Num, line, pos, at_end(i));
        } else {
            i += 1;
            push(&mut out, T::Sym(c), line, pos, at_end(i));
        }
    }
    Ok(out)
}

fn word(t: &[Tok], i: usize, w: &str) -> bool {
    matches!(t.get(i), Some(Tok{t: T::Word(x), ..}) if x == w)
}

fn words(t: &[Tok], i: usize, ws: &[&str]) -> bool {
    ws.iter().enumerate().all(|(k, w)| word(t, i + k, w))
}

fn sym(t: &[Tok], i: usize, c: char) -> bool {
    matches!(t.get(i), Some(Tok{t: T::Sym(x), ..}) if *x == c)
}

fn name_of(t: &Tok) -> Option<String> {
    match &t.t {
        T::Word(w) => Some(w.clone()),
        T::Ident(i) => Some(i.to_lowercase()),
        _ => None,
    }
}

// ---- the lint --------------------------------------------------------------------------------

struct Ctx<'a> {
    statement: usize,
    problems: &'a mut Vec<Problem>,
}

impl Ctx<'_> {
    fn add(&mut self, line: usize, rule: &'static str, message: impl Into<String>) {
        self.problems.push(Problem {
            statement: self.statement,
            line,
            rule,
            message: message.into(),
        });
    }
}

/// Words that put a relation name next to them.
const RELATION_AFTER: [&str; 21] = [
    "from",
    "join",
    "into",
    "update",
    "table",
    "only",
    "references",
    "on",
    "view",
    "index",
    "sequence",
    "trigger",
    "type",
    "function",
    "procedure",
    "exists",
    "like",
    "truncate",
    "inherits",
    "analyze",
    "reindex",
];

const BAD_QUALIFIERS: [&str; 3] = ["public", "pg_catalog", "information_schema"];

/// Functions and words that reach the server's files, programs, other databases or its settings.
const BANNED_WORDS: [(&str, &str); 14] = [
    (
        "set_config",
        "set_config changes the session: a step does not",
    ),
    ("pg_read_file", "files of the server"),
    ("pg_read_binary_file", "files of the server"),
    ("pg_ls_dir", "files of the server"),
    ("lo_import", "files of the server"),
    ("lo_export", "files of the server"),
    ("dblink", "another database"),
    ("dblink_exec", "another database"),
    ("dblink_connect", "another database"),
    ("postgres_fdw", "another database"),
    ("tablespace", "a place on the server's disk"),
    ("pg_terminate_backend", "other sessions"),
    ("pg_cancel_backend", "other sessions"),
    ("pg_reload_conf", "the server's settings"),
];

fn check_references(c: &mut Ctx, t: &[Tok], in_body: bool) {
    for (i, tok) in t.iter().enumerate() {
        // Names that are obop's, or the server's catalogue.
        if let Some(n) = name_of(tok) {
            if n == "obop" || n.starts_with("obop_") || n.starts_with("obop-") {
                c.add(
                    tok.line,
                    "outside-schema",
                    format!("{n:?} is a table or function of obop: a module's SQL never refers to obop's own objects"),
                );
            } else if n.starts_with("pg_") && n != "pg_temp" {
                // A bare `pg_` word is a catalogue table or a server function (`pg_authid`,
                // `pg_read_file`, `pg_sleep`): the implicit `pg_catalog` search finds it without a
                // schema in front.
                c.add(
                    tok.line,
                    "outside-schema",
                    format!("{n:?} belongs to the server's catalogue, not to the module's schema"),
                );
            } else if n == "information_schema" {
                c.add(
                    tok.line,
                    "outside-schema",
                    "information_schema is outside the module's schema",
                );
            }
            if let T::Word(w) = &tok.t {
                for (b, why) in BANNED_WORDS {
                    if w == b || (b == "dblink" && w.starts_with("dblink")) {
                        c.add(tok.line, "outside-schema", format!("{b} is refused: {why}"));
                    }
                }
            }
        }
        // `SECURITY DEFINER`.
        if word(t, i, "security") && word(t, i + 1, "definer") {
            c.add(
                tok.line,
                "security-definer",
                "SECURITY DEFINER would run the function with the owner role's rights, which can read obop's records: write the function as SECURITY INVOKER (the default)",
            );
        }
        // `SET ROLE`, `RESET ROLE`, `SET SESSION AUTHORIZATION`. At the start of a statement only:
        // `UPDATE t SET role = 'x'` sets a column. (A statement of a step that starts with SET or
        // RESET is refused by its kind.)
        if (word(t, i, "set") || word(t, i, "reset")) && at_statement_start(t, i) {
            let mut j = i + 1;
            while word(t, j, "local") || (word(t, j, "session") && !word(t, j + 1, "authorization"))
            {
                j += 1;
            }
            if word(t, j, "role") || words(t, j, &["session", "authorization"]) {
                c.add(
                    tok.line,
                    "role-change",
                    "SET ROLE, RESET ROLE and SET SESSION AUTHORIZATION change who the statement runs as",
                );
            }
            if in_body && word(t, i, "set") && word(t, i + 1, "search_path") {
                c.add(
                    tok.line,
                    "search-path",
                    "a function body does not change the search_path: the function's own SET clause does",
                );
            }
        }
        if !in_body && word(t, 0, "alter") && word(t, i, "set") && word(t, i + 1, "schema") {
            c.add(
                tok.line,
                "outside-schema",
                "SET SCHEMA moves an object to another schema",
            );
        }
        if word(t, i, "owner") && word(t, i + 1, "to") {
            c.add(
                tok.line,
                "role-change",
                "OWNER TO gives an object to another role",
            );
        }
        if word(t, i, "copy") && in_body {
            c.add(
                tok.line,
                "copy",
                "COPY reads or writes the server's files and runs programs",
            );
        }
        // A name qualified with a schema: `q . x`.
        if sym(t, i + 1, '.')
            && let Some(q) = name_of(tok)
            && !matches!(t.get(i + 2).map(|x| &x.t), None)
            && !sym(t, i.wrapping_sub(1), '.')
        {
            let prev = i.checked_sub(1).map(|k| &t[k].t);
            let after_keyword =
                matches!(prev, Some(T::Word(w)) if RELATION_AFTER.contains(&w.as_str()));
            let in_list =
                matches!(prev, Some(T::Sym(',' | '('))) && qualifier_relation_context(t, i);
            let relation = after_keyword || in_list;
            let bad_name = BAD_QUALIFIERS.contains(&q.as_str())
                || q.starts_with("pg_")
                || q.starts_with("mod_")
                || q.starts_with("obop");
            let is_alias = defined_elsewhere(t, i, &q);
            if bad_name && !is_alias {
                c.add(
                    tok.line,
                    "outside-schema",
                    format!("the schema {q:?} is not the module's own: write {{schema}}"),
                );
            } else if relation && !is_alias && !matches!(q.as_str(), "new" | "old" | "excluded") {
                c.add(
                    tok.line,
                    "outside-schema",
                    format!("{q:?} is not the module's own schema: every table, index, view and function of a step is written {{schema}}.name"),
                );
            }
        }
    }
}

/// `FROM a, b.c` and `JOIN (b.c ...`: a relation list after FROM that goes on past a comma.
fn qualifier_relation_context(t: &[Tok], i: usize) -> bool {
    let mut depth = 0i32;
    for k in (0..i).rev() {
        match &t[k].t {
            T::Sym(')') => depth += 1,
            T::Sym('(') => {
                if depth == 0 {
                    return false;
                }
                depth -= 1;
            }
            T::Word(w) if depth == 0 => match w.as_str() {
                "from" | "join" | "using" => return true,
                "select" | "where" | "set" | "values" | "returning" | "group" | "order"
                | "having" | "on" => return false,
                _ => {}
            },
            _ => {}
        }
    }
    false
}

/// Words after which a name is a relation, a column or a value, not an alias.
const NOT_ALIAS_AFTER: [&str; 36] = [
    "from",
    "join",
    "into",
    "update",
    "table",
    "on",
    "references",
    "only",
    "exists",
    "index",
    "view",
    "sequence",
    "type",
    "function",
    "procedure",
    "trigger",
    "like",
    "inherits",
    "truncate",
    "analyze",
    "select",
    "where",
    "and",
    "or",
    "not",
    "set",
    "by",
    "using",
    "when",
    "then",
    "else",
    "returning",
    "case",
    "is",
    "in",
    "to",
];

/// The name occurs in the text as something the text itself defines and that is not a qualifier:
/// an alias (`AS a`, or a name after a table's name), a table named `{schema}.name`, or a
/// subquery's alias.
fn defined_elsewhere(t: &[Tok], at: usize, q: &str) -> bool {
    t.iter().enumerate().any(|(i, x)| {
        if i == at || i == 0 || name_of(x).as_deref() != Some(q) || sym(t, i + 1, '.') {
            return false;
        }
        match &t[i - 1].t {
            T::Word(w) => w == "as" || !NOT_ALIAS_AFTER.contains(&w.as_str()),
            T::Ident(_) | T::Sym(')') => true,
            T::Sym('.') => i >= 2 && t[i - 2].t == T::Schema,
            _ => false,
        }
    })
}

/// The token starts a statement of a function body: first, after `;`, or after a word that
/// opens a block.
fn at_statement_start(t: &[Tok], i: usize) -> bool {
    match i.checked_sub(1).map(|k| &t[k].t) {
        None => true,
        Some(T::Sym(';')) => true,
        Some(T::Word(w)) => matches!(w.as_str(), "begin" | "then" | "else" | "loop" | "do"),
        _ => false,
    }
}

/// `%` specifiers of an `EXECUTE format` template: only `%I`, `%L`, `%%` and the numbered forms
/// `%1$I` and `%1$L`.
fn format_is_safe(s: &str) -> Result<(), String> {
    let c: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < c.len() {
        if c[i] != '%' {
            i += 1;
            continue;
        }
        i += 1;
        match c.get(i) {
            Some('%' | 'I' | 'L') => i += 1,
            Some(d) if d.is_ascii_digit() => {
                let mut j = i;
                while c.get(j).is_some_and(char::is_ascii_digit) {
                    j += 1;
                }
                if c.get(j) == Some(&'$') && matches!(c.get(j + 1), Some('I' | 'L')) {
                    i = j + 2;
                } else {
                    return Err(format!(
                        "the format specifier %{} is not %I or %L",
                        c[i..(j + 2).min(c.len())].iter().collect::<String>()
                    ));
                }
            }
            Some(x) => {
                return Err(format!(
                    "the format specifier %{x} is not %I or %L (%s puts a value into the text as it is)"
                ));
            }
            None => return Err("the template ends in a bare %".into()),
        }
    }
    Ok(())
}

fn check_execute(c: &mut Ctx, t: &[Tok], body: bool) {
    for (i, tok) in t.iter().enumerate() {
        if !word(t, i, "execute") {
            continue;
        }
        // `CREATE TRIGGER ... EXECUTE FUNCTION f()` and `EXECUTE PROCEDURE f()` are not dynamic.
        if word(t, i + 1, "function") || word(t, i + 1, "procedure") {
            continue;
        }
        if !body {
            c.add(
                tok.line,
                "dynamic-sql",
                "EXECUTE outside a function body runs a prepared statement or text: not in a step",
            );
            continue;
        }
        if word(t, i + 1, "format")
            && sym(t, i + 2, '(')
            && let Some(Tok { t: T::Str(tpl), .. }) = t.get(i + 3)
        {
            if let Err(why) = format_is_safe(tpl) {
                c.add(tok.line, "dynamic-sql", format!("EXECUTE format: {why}"));
            }
            // The template is SQL too: the name rules apply to what it names.
            if let Ok(inner) = tokenize(&tpl.replace("%I", "x").replace("%L", "'x'")) {
                let mut sub = Vec::new();
                let mut cc = Ctx {
                    statement: c.statement,
                    problems: &mut sub,
                };
                check_references(&mut cc, &inner, true);
                for mut p in sub {
                    p.line = tok.line;
                    p.message = format!("in the EXECUTE format template: {}", p.message);
                    c.problems.push(p);
                }
            }
            continue;
        }
        c.add(
            tok.line,
            "dynamic-sql",
            "EXECUTE in a function body must be EXECUTE format('template', ...) with a literal template and only %I and %L: SQL built any other way is dynamic SQL",
        );
    }
}

/// The function's own `SET search_path = {schema}, pg_temp` clause is there, and is the only one.
fn check_function_header(c: &mut Ctx, t: &[Tok], line: usize) {
    let mut sanctioned = 0;
    let mut sets = 0;
    for i in 0..t.len() {
        if word(t, i, "set") && word(t, i + 1, "search_path") {
            sets += 1;
            let eq = sym(t, i + 2, '=') || word(t, i + 2, "to");
            if eq
                && matches!(t.get(i + 3).map(|x| &x.t), Some(T::Schema))
                && sym(t, i + 4, ',')
                && word(t, i + 5, "pg_temp")
                && !sym(t, i + 6, ',')
            {
                sanctioned += 1;
            }
        }
    }
    if sanctioned != 1 || sets != 1 {
        c.add(
            line,
            "search-path",
            "a function says SET search_path = {schema}, pg_temp, once: it then runs as its caller and finds its own schema's objects first, and nobody else's",
        );
    }
    // The language: plpgsql or sql.
    let lang = (0..t.len()).find(|&i| word(t, i, "language"));
    let ok = lang.is_some_and(|i| {
        matches!(t.get(i + 1).map(|x| &x.t), Some(T::Word(w)) if w == "plpgsql" || w == "sql")
            || matches!(t.get(i + 1).map(|x| &x.t), Some(T::Str(w)) if w.eq_ignore_ascii_case("plpgsql") || w.eq_ignore_ascii_case("sql"))
    });
    if !ok {
        c.add(
            line,
            "language",
            "a function is LANGUAGE plpgsql or LANGUAGE sql: other languages run code the lint cannot read",
        );
    }
    if (0..t.len()).any(|i| word(t, i, "begin") && word(t, i + 1, "atomic")) {
        c.add(
            line,
            "language",
            "BEGIN ATOMIC bodies are not read by the lint: use AS $$ ... $$",
        );
    }
}

/// Words that start a statement and are not allowed, with what to say.
fn why_not(first: &str) -> &'static str {
    match first {
        "grant" | "revoke" => {
            "grants are made by the platform (`obop modules sql provision` and the runner of the step), never by a step"
        }
        "set" | "reset" | "show" | "discard" => "a step does not change the session",
        "do" => {
            "DO runs a block that the lint cannot read: write a function and call it from a trigger"
        }
        "execute" | "prepare" | "deallocate" => "prepared statements and EXECUTE are dynamic SQL",
        "copy" => "COPY reads and writes files and runs programs on the server",
        "select" => "a step changes things: use INSERT ... SELECT, UPDATE or DELETE",
        "begin" | "start" | "commit" | "end" | "rollback" | "savepoint" | "release" | "abort" => {
            "the runner owns the transaction"
        }
        "lock" | "vacuum" | "cluster" | "checkpoint" => "not allowed in a step",
        "listen" | "notify" | "unlisten" => "not allowed in a step",
        _ => "not on the list of statements a step may use",
    }
}

fn check_statement_kind(c: &mut Ctx, t: &[Tok]) -> bool {
    let line = t[0].line;
    let Some(Tok {
        t: T::Word(first), ..
    }) = t.first()
    else {
        c.add(line, "statement-kind", "a statement starts with a keyword");
        return false;
    };
    let rest = |n: usize| {
        let mut i = n;
        // Skip `OR REPLACE`, `UNIQUE`, `UNLOGGED`, `CONSTRAINT`, `MATERIALIZED`, `TEMP` is not
        // skipped: a temporary object is not in the module's schema.
        loop {
            if words(t, i, &["or", "replace"]) {
                i += 2;
            } else if word(t, i, "unique") || word(t, i, "unlogged") {
                i += 1;
            } else {
                return i;
            }
        }
    };
    let ok = match first.as_str() {
        "create" => {
            let i = rest(1);
            let i2 = if word(t, i, "constraint") { i + 1 } else { i };
            [
                "table",
                "index",
                "view",
                "sequence",
                "trigger",
                "function",
                "procedure",
                "type",
            ]
            .iter()
            .any(|k| word(t, i2, k))
                || words(t, i2, &["materialized", "view"])
        }
        "alter" => ["table", "index", "sequence"].iter().any(|k| word(t, 1, k)),
        "drop" => {
            [
                "table",
                "index",
                "view",
                "sequence",
                "trigger",
                "function",
                "procedure",
                "type",
            ]
            .iter()
            .any(|k| word(t, 1, k))
                || words(t, 1, &["materialized", "view"])
        }
        "insert" | "update" | "delete" | "with" | "comment" | "analyze" | "reindex" => true,
        "refresh" => words(t, 1, &["materialized", "view"]),
        _ => false,
    };
    if !ok {
        let what: String = t
            .iter()
            .take(3)
            .filter_map(|x| match &x.t {
                T::Word(w) => Some(w.to_uppercase()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(" ");
        let rule = match first.as_str() {
            "grant" | "revoke" => "grant",
            "do" | "execute" | "prepare" => "dynamic-sql",
            "copy" => "copy",
            "create" | "alter" | "drop"
                if t.iter()
                    .take(3)
                    .any(|x| matches!(&x.t, T::Word(w) if w == "role" || w == "user" || w == "group" || w == "default" || w == "privileges")) =>
            {
                "role-change"
            }
            "set" | "reset" => "role-change",
            _ => "statement-kind",
        };
        c.add(line, rule, format!("{what}: {}", why_not(first)));
    }
    ok
}

/// Lint the text of one step. On success, its statements; otherwise every problem found.
pub fn lint(sql: &str, kind: SqlKind) -> Result<Vec<Statement>, Vec<Problem>> {
    let toks = match tokenize(sql) {
        Ok(t) => t,
        Err((line, m)) => {
            return Err(vec![Problem {
                statement: 0,
                line,
                rule: "syntax",
                message: m,
            }]);
        }
    };
    let mut groups: Vec<&[Tok]> = Vec::new();
    let mut from = 0;
    for (i, t) in toks.iter().enumerate() {
        if t.t == T::Sym(';') {
            if i > from {
                groups.push(&toks[from..i]);
            }
            from = i + 1;
        }
    }
    if from < toks.len() {
        groups.push(&toks[from..]);
    }
    let mut problems = Vec::new();
    let mut out = Vec::new();
    if groups.is_empty() {
        problems.push(Problem {
            statement: 0,
            line: 1,
            rule: "statement-kind",
            message: "the step has no statement".into(),
        });
    }
    for (n, g) in groups.iter().enumerate() {
        let mut c = Ctx {
            statement: n + 1,
            problems: &mut problems,
        };
        let line = g[0].line;
        let known = check_statement_kind(&mut c, g);
        // Braces other than the placeholder.
        for tok in g.iter() {
            if matches!(tok.t, T::Sym('{') | T::Sym('}')) {
                c.add(
                    tok.line,
                    "placeholder",
                    "only {schema} is a placeholder: a brace outside a string is not SQL",
                );
            }
        }
        if !g.iter().any(|x| x.t == T::Schema) {
            c.add(
                line,
                "placeholder",
                "the statement does not use {schema}: every statement of a step names the module's schema, so that a statement that refers to no table of the module cannot pass",
            );
        }
        check_references(&mut c, g, false);
        check_execute(&mut c, g, false);
        let is_function = known
            && (word(g, 0, "create"))
            && g.iter()
                .take(5)
                .any(|x| matches!(&x.t, T::Word(w) if w == "function" || w == "procedure"));
        if is_function {
            check_function_header(&mut c, g, line);
        }
        // Bodies and function bodies given as strings.
        for tok in g.iter() {
            let inner = match &tok.t {
                T::Body(b) => Some(b.as_str()),
                T::Str(s)
                    if is_function
                        && g.iter().any(|x| matches!(&x.t, T::Word(w) if w == "as"))
                        && s.contains(char::is_whitespace) =>
                {
                    Some(s.as_str())
                }
                _ => None,
            };
            let Some(body) = inner else { continue };
            if !is_function {
                // A dollar-quoted text in a statement that is not a function: a literal.
                continue;
            }
            match tokenize(body) {
                Ok(bt) => {
                    let mut sub = Vec::new();
                    {
                        let mut cc = Ctx {
                            statement: n + 1,
                            problems: &mut sub,
                        };
                        check_references(&mut cc, &bt, true);
                        check_execute(&mut cc, &bt, true);
                    }
                    for mut p in sub {
                        p.line += tok.line - 1;
                        c.problems.push(p);
                    }
                }
                Err((l, m)) => c.add(tok.line + l - 1, "syntax", format!("in the body: {m}")),
            }
        }
        if kind == SqlKind::Sql
            && g.iter()
                .any(|x| matches!(&x.t, T::Word(w) if w == "concurrently"))
        {
            c.add(
                line,
                "concurrently",
                "CONCURRENTLY cannot run in a transaction: make the step SqlConcurrent",
            );
        }
        if kind == SqlKind::SqlConcurrent {
            check_rerunnable(&mut c, g);
        }
        let end = g.last().map_or(0, |x| x.end);
        let start = g[0].start;
        out.push(Statement {
            text: sql[start..end].to_string(),
            line,
            class: ddl::Class::None,
        });
    }
    if !problems.is_empty() {
        return Err(problems);
    }
    // What each statement costs, from the text the database will get.
    for (n, s) in out.iter_mut().enumerate() {
        match ddl::classify(&s.text.replace("{schema}", "mod_x")) {
            Ok(class) => s.class = class,
            Err(e) => problems.push(Problem {
                statement: n + 1,
                line: s.line,
                rule: "unpriced",
                message: e,
            }),
        }
    }
    if problems.is_empty() {
        Ok(out)
    } else {
        Err(problems)
    }
}

/// A step that is resumed runs its statements again: they must be written so that a second run
/// changes nothing.
fn check_rerunnable(c: &mut Ctx, t: &[Tok]) {
    let line = t[0].line;
    let creates = word(t, 0, "create") && !words(t, 1, &["or", "replace"]);
    let drops = word(t, 0, "drop");
    let adds_column = word(t, 0, "alter")
        && (0..t.len()).any(|i| {
            word(t, i, "add")
                && (word(t, i + 1, "column")
                    || !word(t, i + 1, "constraint")
                        && !word(t, i + 1, "primary")
                        && !word(t, i + 1, "unique")
                        && !word(t, i + 1, "foreign")
                        && !word(t, i + 1, "check"))
        });
    let has_if = (0..t.len())
        .any(|i| words(t, i, &["if", "not", "exists"]) || words(t, i, &["if", "exists"]));
    if (creates || drops || adds_column) && !has_if {
        c.add(
            line,
            "rerunnable",
            "a SqlConcurrent step is resumed after an interruption and its statements run again: write IF NOT EXISTS or IF EXISTS",
        );
    }
}

/// The text of a step reduced to what a reviewer would call a change: comments, blank lines and
/// indentation do not count (the same idea as `ledger::normalise_source`, for SQL).
pub fn normalise(sql: &str) -> String {
    let mut out = String::new();
    for line in sql.lines() {
        let l = line.trim();
        if l.is_empty() || l.starts_with("--") {
            continue;
        }
        out.push_str(l);
        out.push('\n');
    }
    out
}
