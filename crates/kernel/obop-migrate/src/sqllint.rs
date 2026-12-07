//! The lint of a native module's SQL migration steps (D99, S2).
//!
//! A step is SQL text that the owner role runs against the module's schema `mod_<id>`. The module
//! role of S1 cannot create anything and cannot read obop's tables, but the owner role can do both,
//! so the text of a step is read before it is stored or run. The lint refuses, with the line and
//! the rule:
//!
//! - **dynamic SQL**: `DO`, a top-level `EXECUTE`, and `EXECUTE` in a function body unless it is
//!   `EXECUTE format('literal', ...)` whose literal has only `%I`, `%L` and `%%` in it, and whose
//!   placeholders stand where a name or a value stands (after `FROM`, `INTO`, `UPDATE`, `JOIN`,
//!   `TABLE`, `SET`, `WHERE`, `AND`, a bracket, a comma, a dot or an operator), never where a word
//!   of the statement stands: `quote_ident` leaves `drop`, `rule`, `alter` and the like bare, so
//!   `format('%I %I', 'drop', 'rule')` would build a keyword. The numbered forms `%1$I` and `%1$L`
//!   are read as the plain ones. A placeholder before a dot stands for a schema and is refused:
//!   write `{schema}.%I`. A statement of a template that has a placeholder starts with `SELECT`,
//!   `INSERT`, `UPDATE`, `DELETE`, `WITH`, `CREATE`, `ALTER`, `DROP`, `TRUNCATE`, `COMMENT`,
//!   `REFRESH`, `ANALYZE` or `REINDEX` written out, and a `%I` followed by a bracket is a table, a
//!   view, an index or a type, never a function. A template must tokenize: one that leaves a
//!   comment, a string, a dollar-quoted text or a quoted name open is refused, because an argument
//!   closes it and the text after it is a statement of the argument's own. A template makes no
//!   function and no procedure: the body of one is read only where it is written in the step. `EXECUTE FUNCTION f()` and `EXECUTE PROCEDURE f()` are not dynamic only as
//!   the last clause of a `CREATE TRIGGER`: in a body `function` and `procedure` are names of
//!   variables, and `EXECUTE function;` runs the text in one. A function of the module with the
//!   name `format` or `set_config` is refused, because a call of `format` with a signature that
//!   fits better would be made to it and not to the server's;
//! - **`SECURITY DEFINER`**: a function that would run with the owner's rights (`SECURITY INVOKER`
//!   is the default and is allowed);
//! - **anything outside the module's schema**: a statement without `{schema}`, a name qualified
//!   with `public`, `pg_catalog`, `information_schema`, another `mod_*` schema or any schema but
//!   `{schema}` where a relation is meant (after `FROM`, `JOIN`, `USING`, `INTO`, `UPDATE`, `CALL`
//!   and the other words that precede one), a name that starts with `obop` or `pg_`, `dblink`,
//!   large-object and file functions, `OWNER TO`, `SET SCHEMA` (also in a function body),
//!   `TABLESPACE`;
//! - **grants and role changes**: `GRANT`, `REVOKE`, `CREATE ROLE`, `ALTER ROLE`, `SET ROLE`,
//!   `RESET ROLE`, `SET SESSION AUTHORIZATION`, `ALTER DEFAULT PRIVILEGES`. The
//!   platform makes the grants (`obop modules sql provision` and the runner of the step); the same in a
//!   function body, where they would run as the owner role when a statement of the step makes a
//!   trigger fire;
//! - **`set_config`**, except `set_config('mod_<id>.<name>', value, true)` (see [`lint_for`]): the
//!   name is a plain literal in the module's own namespace and the third argument is the word
//!   `true`, so the setting ends with the transaction. Every other call is refused;
//! - **functions that run the text they are given** (`query_to_xml` and every other `*_to_xml`,
//!   `ts_stat`) and the large-object functions (`lo_*`). The word rules read a quoted name
//!   (`"query_to_xml"`) and a unicode-escaped one (`U&"pg\005fauthid"`) as the server reads it;
//!   `UESCAPE` is refused, because the lint does not follow another escape character;
//! - **`COPY`**, in any form (`COPY ... PROGRAM` runs a command, `COPY ... FROM 'file'` reads the
//!   server's files);
//! - every function (`CREATE FUNCTION`, `CREATE PROCEDURE`) without `SET search_path = {schema},
//!   pg_temp`, every language but `plpgsql` and `sql`, and a function with a second `language`
//!   word (a parameter named `language`);
//! - every statement kind that is not on the list below (`SELECT` is not on it: a step changes
//!   things, and a query that changes something is an `INSERT`, `UPDATE` or `DELETE`). A `WITH` must lead to an
//!   `INSERT`, `UPDATE` or `DELETE`;
//! - in a `SqlConcurrent` step, a statement of a shape that plainly changes more on a second run: an
//!   `INSERT` without `ON CONFLICT` or `WHERE NOT EXISTS`, an `UPDATE` without a `WHERE` or that
//!   sets a column from its own value, and a `CREATE`, `DROP` or `ADD COLUMN` without `IF [NOT]
//!   EXISTS`. Whether a second run changes nothing is for the author to make sure of.
//!
//! What it allows: `CREATE` of a table, index, view, materialized view, sequence, trigger,
//! function, procedure or type; `ALTER` of a table, index or sequence; `DROP` of those and of
//! views and types; `INSERT`, `UPDATE`, `DELETE`, `WITH`, `COMMENT`, `ANALYZE`, `REFRESH
//! MATERIALIZED VIEW` and `REINDEX`.
//!
//! Where the text is `{schema}`, the runner puts the schema's name. Only that placeholder exists.
//!
//! **The read view of a typed model** (D99 Decision 18). A name that starts with `_own_` is obop's:
//! the lint reads the name, however it is qualified or quoted, and not only `{schema}._own_x`. A
//! declared view is read in `FROM`, `JOIN` and `USING` and nowhere else (`import-write`), a row lock
//! on it (`FOR UPDATE`, `FOR SHARE`) is refused (`row-lock`), an undeclared one or one in another
//! schema is refused (`outside-schema`), and a string that holds the name as a word is refused.
//! A string constant is read as the server reads it: the escapes of `E'...'` and `U&'...'` are
//! decoded, and two constants with a line break between them are one. The tokenizer agrees with the
//! server's scanner on the line break (a line feed, a carriage return and the two together are one
//! break each: a `--` comment ends at any of them, and two constants are joined across any of them),
//! on white space (a space, a tab, a line feed, a carriage return, a form feed and a vertical tab,
//! and nothing else) and on names (every character outside ASCII is a letter of a name, so a
//! no-break space is no blank). A text with a zero character is refused. A function body written as
//! a string of its own with an escape form or a backslash is refused (`escape-body`): write it as
//! `AS $$ ... $$`. The lint reads words and not values, so it does not see a name that a function
//! builds from pieces (`'_o' || 'wn_x'`, `chr()`, text decoded from hex) and hands to `EXECUTE
//! format`, and it does not see a write to a view of the module's own that is made over the read
//! view. The database refuses those writes: the owner role holds no write right on the view (an
//! owner role that is not a superuser), and three rules on the view fail a write to it or to a
//! view over it (any owner role, a superuser too; `obop-storage`, `modread`). What an owner role
//! can still do on purpose is in D99 Decision 18.
//!
//! **What this is not.** It is a guard against a mistake and against a copy-paste from a source
//! that was not written for obop, read by a person in review too. The native module is trusted
//! code (D98): it can run anything on its own connection. What the roles hold for a statement that
//! gets past the lint is the module role of S1 (it cannot read obop's records) and the rule that
//! the runner runs only what the lint passed. The lint reads tokens, not the parse tree: a
//! determined author can get around the name rules, which is why the rules about the roles do not
//! depend on it. Three things get past it on purpose, because the owner role is trusted code
//! (D99 Decision 11), and they are the whole list: a statement that names a table of another schema
//! through an alias that is also a schema name (`DELETE FROM public.x USING {schema}.t AS public`,
//! which writes the typed table, or reads its undeclared columns into a view of the module's own
//! schema); a name written in a string that a function turns into an object (`nextval('public.x')`);
//! and what a superuser or a role that can `GRANT` as the owner does by hand. A schema built from
//! placeholders, an argument that closes a comment or a string of the template, and a function made
//! by a template are not among them: each is refused (D99 Decision 18 (m), with the test under each
//! claim).

use crate::ddl;

/// How a step runs (D99 Decision 8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SqlKind {
    /// All statements and the ledger row in one transaction.
    Sql,
    /// One statement per transaction, a `partial` ledger row first, resumable. For `CREATE INDEX
    /// CONCURRENTLY` and a backfill in pieces. Every statement must be safe to run again (the lint
    /// refuses the shapes that plainly are not; the rest is the author's to make sure of).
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
    /// `concurrently`, `rerunnable`, `unpriced`, `syntax`, `setting`, `import-write`, `row-lock`,
    /// `escape-body`.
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
    /// The statement writes rows (`INSERT`, `UPDATE`, `DELETE`, a `WITH` that leads to one of them,
    /// or `REFRESH MATERIALIZED VIEW`) and changes no object. A restore replays a step without
    /// these: the rows come from the backup (D99, S3a).
    pub writes_rows: bool,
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

/// The byte offsets at which a line starts, the first line apart. The server's scanner ends a line
/// at a line feed, at a carriage return, and at the two together (one break); so does this.
fn line_starts(sql: &str) -> Vec<usize> {
    let bytes = sql.as_bytes();
    let mut starts = Vec::new();
    let mut k = 0;
    while k < bytes.len() {
        match bytes[k] {
            b'\n' => starts.push(k + 1),
            b'\r' => {
                if bytes.get(k + 1) == Some(&b'\n') {
                    k += 1;
                }
                starts.push(k + 1);
            }
            _ => {}
        }
        k += 1;
    }
    starts
}

/// The line, counted from 1, of the byte offset `pos`.
fn line_at(starts: &[usize], pos: usize) -> usize {
    1 + starts.partition_point(|&s| s <= pos)
}

/// What the server's scanner calls white space: a space, a tab, a line feed, a carriage return, a
/// form feed and a vertical tab. Nothing else is: a no-break space or a line separator is a letter
/// of a name to the server.
fn is_blank(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{b}' | '\u{c}')
}

/// The first character of a name or a word, as the server's scanner reads it: a letter of the
/// alphabet, an underscore, or any character outside ASCII (the server takes every byte from 128
/// up as a letter of a name).
fn is_name_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_' || !c.is_ascii()
}

/// A character that goes on a name: a start, a digit, or (in a name, not in a dollar-quote tag) `$`.
fn is_name_char(c: char) -> bool {
    is_name_start(c) || c.is_ascii_digit() || c == '$'
}

fn tokenize(sql: &str) -> Result<Vec<Tok>, (usize, String)> {
    // The wire protocol ends a query at a zero byte (and the client refuses a text that has one):
    // what follows it would be read by the lint and never by the server.
    if let Some(p) = sql.find('\0') {
        return Err((
            line_at(&line_starts(sql), p),
            "the text has a zero character in it, which a query cannot hold".into(),
        ));
    }
    let b: Vec<(usize, char)> = sql.char_indices().collect();
    let at_end = |i: usize| b.get(i).map_or(sql.len(), |x| x.0);
    let starts = line_starts(sql);
    let line_of = |pos: usize| line_at(&starts, pos);
    let mut out: Vec<Tok> = Vec::new();
    let mut i = 0;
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
        let line = line_of(pos);
        if is_blank(c) {
            i += 1;
        } else if c == '-' && b.get(i + 1).map(|x| x.1) == Some('-') {
            // A comment ends at a line feed or at a carriage return: the server's scanner takes
            // either as the end of a line.
            while i < b.len() && b[i].1 != '\n' && b[i].1 != '\r' {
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
                    (Some(_), _) => i += 1,
                    (None, _) => return Err((start_line, "a comment is not closed".into())),
                }
            }
        } else if c == '\'' {
            let start_line = line;
            // `E'...'` has C-style escapes (a backslash and the next characters stand for one
            // character, or a byte), and `U&'...'` has unicode escapes: the lint reads the text
            // the server will read, so a name or a keyword written with an escape is seen.
            let escapes =
                matches!(out.last(), Some(Tok{t: T::Word(w), end, ..}) if w == "e" && *end == pos);
            let unicode = !escapes
                && out.len() >= 2
                && matches!(&out[out.len() - 1], Tok{t: T::Sym('&'), end, ..} if *end == pos)
                && matches!(&out[out.len() - 2], Tok{t: T::Word(w), end, ..}
                    if w == "u" && *end == out[out.len() - 1].start);
            let first = if escapes {
                out.pop().map_or(pos, |t| t.start)
            } else if unicode {
                out.pop();
                out.pop().map_or(pos, |t| t.start)
            } else {
                pos
            };
            let mut s: Vec<u8> = Vec::new();
            i += 1;
            loop {
                match b.get(i).map(|x| x.1) {
                    None => return Err((start_line, "a string literal is not closed".into())),
                    Some('\\') if escapes => {
                        i = decode_escape(&b, i, &mut s);
                    }
                    Some('\'') if b.get(i + 1).map(|x| x.1) == Some('\'') => {
                        s.push(b'\'');
                        i += 2;
                    }
                    Some('\'') => {
                        i += 1;
                        // Two string constants with a line break between them are one:
                        // `'abc'<newline>'def'`. The server's scanner reads it so: blanks and
                        // `--` comments, then ONE line break (a line feed or a carriage return),
                        // then blanks and whole comment lines, then the quote. A carriage return
                        // alone is a line break, and a vertical tab is a blank.
                        let at = |k: usize| b.get(k).map(|x| x.1);
                        let mut k = i;
                        loop {
                            match at(k) {
                                Some(' ' | '\t' | '\u{b}' | '\u{c}') => k += 1,
                                Some('-') if at(k + 1) == Some('-') => {
                                    while at(k).is_some_and(|x| x != '\n' && x != '\r') {
                                        k += 1;
                                    }
                                }
                                _ => break,
                            }
                        }
                        let mut joined = false;
                        if matches!(at(k), Some('\n' | '\r')) {
                            k += 1;
                            loop {
                                match at(k) {
                                    Some(x) if is_blank(x) => k += 1,
                                    Some('-') if at(k + 1) == Some('-') => {
                                        while at(k).is_some_and(|x| x != '\n' && x != '\r') {
                                            k += 1;
                                        }
                                    }
                                    _ => break,
                                }
                            }
                            joined = at(k) == Some('\'');
                        }
                        if joined {
                            i = k + 1;
                            continue;
                        }
                        break;
                    }
                    Some(ch) => {
                        let mut buf = [0u8; 4];
                        s.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                        i += 1;
                    }
                }
            }
            let s = String::from_utf8_lossy(&s).into_owned();
            let s = if unicode { unescape_unicode(&s) } else { s };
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
            // `U&"pg\005fauthid"`: a name with unicode escapes. The `U&` before it is two tokens
            // that touch the quote, and the lint reads the name the server will read.
            let unicode = out.len() >= 2
                && matches!(&out[out.len() - 1], Tok{t: T::Sym('&'), end, ..} if *end == pos)
                && matches!(&out[out.len() - 2], Tok{t: T::Word(w), end, ..}
                    if w == "u" && *end == out[out.len() - 1].start);
            let (name, first) = if unicode {
                out.pop();
                let u = out.pop().map_or(pos, |t| t.start);
                (unescape_unicode(&name), u)
            } else {
                (name, pos)
            };
            push(&mut out, T::Ident(name), line, first, at_end(i));
        } else if c == '$' && b.get(i + 1).is_some_and(|d| d.1.is_ascii_digit()) {
            i += 1;
            while i < b.len() && b[i].1.is_ascii_digit() {
                i += 1;
            }
            push(&mut out, T::Num, line, pos, at_end(i));
        } else if c == '$' {
            // A dollar-quote tag is a name without a `$` in it. Its first character is not a
            // digit: a digit after `$` is a parameter, read above.
            let mut j = i + 1;
            while j < b.len() && is_name_char(b[j].1) && b[j].1 != '$' {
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
            let stop = tag_end + found + tag.len();
            while i < b.len() && b[i].0 < stop {
                i += 1;
            }
            push(&mut out, T::Body(body.to_string()), start_line, pos, stop);
        } else if c == '{' && sql[pos..].starts_with("{schema}") {
            i += "{schema}".len();
            push(&mut out, T::Schema, line, pos, pos + "{schema}".len());
        } else if is_name_start(c) {
            // A word is read as the server reads it: every character outside ASCII belongs to it.
            while i < b.len() && is_name_char(b[i].1) {
                i += 1;
            }
            let w = sql[pos..at_end(i)].to_lowercase();
            push(&mut out, T::Word(w), line, pos, at_end(i));
        } else if c.is_ascii_digit() {
            while i < b.len() && (b[i].1.is_ascii_alphanumeric() || b[i].1 == '.' || b[i].1 == '_')
            {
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

/// The backslash escape of an `E'...'` string at `b[i]` (the backslash): what the server's scanner
/// makes of it, written to `out` as bytes (an octal or hex escape is a byte, and the bytes of a
/// string make UTF-8 together). Returns the index after the escape. `\0`-style escapes that make a
/// zero byte, and malformed `\u` and `\U`, are errors for the server; here they add nothing.
fn decode_escape(b: &[(usize, char)], i: usize, out: &mut Vec<u8>) -> usize {
    let at = |k: usize| b.get(k).map(|x| x.1);
    let Some(n) = at(i + 1) else { return i + 1 };
    let push_char = |out: &mut Vec<u8>, ch: char| {
        let mut buf = [0u8; 4];
        out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
    };
    match n {
        '0'..='7' => {
            let mut v: u32 = 0;
            let mut k = i + 1;
            while k < i + 4 && at(k).is_some_and(|d| ('0'..='7').contains(&d)) {
                v = v * 8 + at(k).and_then(|d| d.to_digit(8)).unwrap_or(0);
                k += 1;
            }
            if v & 0xff != 0 {
                out.push((v & 0xff) as u8);
            }
            k
        }
        'x' => {
            let mut v: u32 = 0;
            let mut k = i + 2;
            while k < i + 4 && at(k).is_some_and(|d| d.is_ascii_hexdigit()) {
                v = v * 16 + at(k).and_then(|d| d.to_digit(16)).unwrap_or(0);
                k += 1;
            }
            if k == i + 2 {
                out.push(b'x');
            } else if v != 0 {
                out.push(v as u8);
            }
            k
        }
        'u' | 'U' => {
            let len = if n == 'u' { 4 } else { 8 };
            let hex = |from: usize, len: usize| -> Option<u32> {
                let s: String = (from..from + len).filter_map(at).collect();
                (s.chars().count() == len && s.chars().all(|d| d.is_ascii_hexdigit()))
                    .then(|| u32::from_str_radix(&s, 16).ok())
                    .flatten()
            };
            let Some(mut v) = hex(i + 2, len) else {
                out.push(n as u8);
                return i + 2;
            };
            let mut k = i + 2 + len;
            // A high surrogate and the low one after it make one character.
            if (0xD800..0xDC00).contains(&v)
                && at(k) == Some('\\')
                && matches!(at(k + 1), Some('u'))
                && let Some(lo) = hex(k + 2, 4)
                && (0xDC00..0xE000).contains(&lo)
            {
                v = 0x10000 + ((v - 0xD800) << 10) + (lo - 0xDC00);
                k += 6;
            }
            if let Some(ch) = char::from_u32(v).filter(|ch| *ch != '\0') {
                push_char(out, ch);
            }
            k
        }
        'b' => {
            out.push(8);
            i + 2
        }
        'f' => {
            out.push(12);
            i + 2
        }
        'n' => {
            out.push(b'\n');
            i + 2
        }
        'r' => {
            out.push(b'\r');
            i + 2
        }
        't' => {
            out.push(b'\t');
            i + 2
        }
        other => {
            push_char(out, other);
            i + 2
        }
    }
}

/// The name that `U&"..."` (and the text of `U&'...'`) stands for with the default escape
/// character: `\XXXX`, `\+XXXXXX` and `\\`, with a high and a low surrogate making one character.
/// What is not a well-formed escape stays as written (the server would refuse it).
fn unescape_unicode(s: &str) -> String {
    let c: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    let hex_at = |from: usize, len: usize| -> Option<u32> {
        let h: String = c.iter().skip(from).take(len).collect();
        (h.chars().count() == len && h.chars().all(|d| d.is_ascii_hexdigit()))
            .then(|| u32::from_str_radix(&h, 16).ok())
            .flatten()
    };
    while i < c.len() {
        if c[i] != '\\' {
            out.push(c[i]);
            i += 1;
            continue;
        }
        let (skip, len) = match c.get(i + 1) {
            Some('\\') => {
                out.push('\\');
                i += 2;
                continue;
            }
            Some('+') => (2, 6),
            _ => (1, 4),
        };
        match hex_at(i + skip, len) {
            Some(mut v) => {
                let mut next = i + skip + len;
                if skip == 1
                    && (0xD800..0xDC00).contains(&v)
                    && c.get(next) == Some(&'\\')
                    && let Some(lo) = hex_at(next + 1, 4)
                    && (0xDC00..0xE000).contains(&lo)
                {
                    v = 0x10000 + ((v - 0xD800) << 10) + (lo - 0xDC00);
                    next += 5;
                }
                match char::from_u32(v) {
                    Some(ch) => {
                        out.push(ch);
                        i = next;
                    }
                    None => {
                        out.push('\\');
                        i += 1;
                    }
                }
            }
            None => {
                out.push('\\');
                i += 1;
            }
        }
    }
    out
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

/// The schema key of the entries of `Ctx::imports` that are the module's own read views (D99
/// Decision 18): `{schema}._own_<model>`.
pub const SELF_SCHEMA: &str = "{schema}";

/// The prefix of the read views obop makes in a module's schema (D99 Decision 18). It is obop's:
/// a name that starts with it is the view of a declared read, or it is refused.
const OWN_PREFIX: &str = "_own_";

struct Ctx<'a> {
    statement: usize,
    problems: &'a mut Vec<Problem>,
    /// The module whose text this is, when the caller said (`lint_for`): the only namespace a
    /// `set_config` may name.
    module: Option<&'a str>,
    /// The views of other modules that this module declared it imports (D99 Decision 17), as
    /// the exporter's schema and the view: the only names of another module's schema a statement
    /// may use, and only for reading.
    imports: &'a [(String, String)],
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

const BAD_QUALIFIERS: [&str; 3] = ["public", "pg_catalog", "information_schema"];

/// Functions and words that reach the server's files, programs, other databases or its settings.
const BANNED_WORDS: [(&str, &str); 13] = [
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
        // A function with the name of one that the lint trusts in a call.
        if let Some((k, name)) = created_function_name(t, i)
            && let Some((_, rule, why)) = TRUSTED_FUNCTIONS.iter().find(|(n, ..)| *n == name)
        {
            c.add(t[k].line, rule, format!("a function named {name}: {why}"));
        }
        // Names that are obop's, or the server's catalogue.
        if let Some(n) = name_of(tok) {
            if n == "obop" || n.starts_with("obop_") || n.starts_with("obop-") {
                c.add(
                    tok.line,
                    "outside-schema",
                    format!("{n:?} is a table or function of obop: a module's SQL never refers to obop's own objects"),
                );
            } else if n.starts_with("pg_") && n != "pg_temp" && !get_diagnostics_item(t, i) {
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
            // The same rules for a quoted name: `"query_to_xml"(...)` is the function. The name
            // is read in lower case, as for the rules above; a quoted name in upper case is
            // another name to the server, and the lint refuses it too, which is the careful side.
            {
                let w = &n;
                if w == "set_config" {
                    check_set_config(c, t, i);
                }
                for (b, why) in BANNED_WORDS {
                    if w == b || (b == "dblink" && w.starts_with("dblink")) {
                        c.add(tok.line, "outside-schema", format!("{b} is refused: {why}"));
                    }
                }
                // Functions that run the SQL text they are given (`query_to_xml('select ...')`,
                // `ts_stat('select ...')`) are dynamic SQL under another name, and the
                // large-object functions work on the whole database, not on the module's schema.
                if sym(t, i + 1, '(') {
                    if w.contains("_to_xml") || w == "ts_stat" {
                        c.add(
                            tok.line,
                            "dynamic-sql",
                            format!("{w} runs the SQL text it is given: that is dynamic SQL"),
                        );
                    }
                    if w.starts_with("lo_") {
                        c.add(
                            tok.line,
                            "outside-schema",
                            format!("{w} works on large objects, which belong to the database and not to the module's schema"),
                        );
                    }
                }
            }
        }
        // `UESCAPE` names another escape character, which the lint does not follow.
        if word(t, i, "uescape") {
            c.add(
                tok.line,
                "outside-schema",
                "UESCAPE is refused: the lint reads unicode escapes with the default escape character only",
            );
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
            // The name may be quoted: `SET LOCAL "role"` is the same setting as `SET LOCAL role`.
            let quoted_role = matches!(
                t.get(j).and_then(name_of).as_deref(),
                Some("role" | "session_authorization")
            );
            if quoted_role || words(t, j, &["session", "authorization"]) {
                c.add(
                    tok.line,
                    "role-change",
                    "SET ROLE, RESET ROLE and SET SESSION AUTHORIZATION change who the statement runs as",
                );
            }
            if in_body && word(t, i, "set") {
                check_set_clause(c, t, i, false);
            }
            if in_body
                && word(t, i, "set")
                && t.get(j).and_then(name_of).as_deref() == Some("search_path")
            {
                c.add(
                    tok.line,
                    "search-path",
                    "a function body does not change the search_path: the function's own SET clause does",
                );
            }
        }
        // `RESET search_path`, `RESET ALL`, `RESET statement_timeout`, and every other `RESET` in a
        // function body or a template. The function's own `SET search_path = {schema}, pg_temp` is
        // undone by `RESET search_path` or `RESET ALL`, and the connection's own path (which holds
        // the store's schema) is then the one that finds an unqualified name; `RESET
        // statement_timeout` lifts the limit the runner sets. A step needs none of them. (A word
        // `reset` that is a column or a variable is followed by `=` or a dot, or comes after one.)
        if in_body && word(t, i, "reset") && !reset_is_a_name(t, i) {
            c.add(
                tok.line,
                "setting",
                "RESET in a function body or a template is refused: RESET search_path or RESET ALL undoes the function's own search_path, and RESET of a time limit lifts the limit the runner sets. A step needs none of them (a column or a variable named reset: rename it)",
            );
        }
        // `ALTER ... SET SCHEMA`, at the top of a step and in a function body (where the statement
        // that holds the words starts after a `;` or a word that opens a block).
        if word(t, i, "set")
            && word(t, i + 1, "schema")
            && (if in_body {
                statement_verb(t, i) == Some("alter")
            } else {
                word(t, 0, "alter")
            })
        {
            c.add(
                tok.line,
                "outside-schema",
                "SET SCHEMA moves an object to another schema",
            );
        }
        // A statement of a function body runs as the owner role when a statement of the same
        // step makes it fire (a trigger on an `INSERT` of the step): it may do no more than a
        // statement of a step may.
        if in_body && at_statement_start(t, i) {
            check_body_statement(c, t, i);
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
        // D99 Decision 18: the read view of one of the module's own typed models, `_own_<model>`,
        // which obop makes from `NativeModule::sql_reads`. Every way a statement can name it is
        // read here, by the name and not by the way it is qualified: `{schema}._own_x`, `_own_x`
        // (found through the search path), `"_own_x"`, `public._own_x`, `ONLY _own_x`, and so on.
        if matches!(tok.t, T::Word(_) | T::Ident(_))
            && let Some(name) = name_of(tok)
            && name.starts_with(OWN_PREFIX)
        {
            check_own_view(c, t, i, &name);
        }
        // A name qualified with a schema: `q . x`. A qualifier is a schema unless the statement
        // itself defines it as an alias, a table, a variable or the like (then it is a column's
        // qualifier). Every position counts, not a list of the words before a relation: a name
        // after a comma that follows a `JOIN ... ON` condition, a type, an `INHERITS (a.b)` and an
        // `OWNED BY a.b.c` all name a relation in a schema.
        if sym(t, i + 1, '.')
            && let Some(q) = name_of(tok)
            && !q.starts_with(OWN_PREFIX)
            && t.get(i + 2).is_some()
            && !sym(t, i.wrapping_sub(1), '.')
        {
            let bad_name = BAD_QUALIFIERS.contains(&q.as_str())
                || q.starts_with("pg_")
                || q.starts_with("mod_")
                || q.starts_with("obop");
            // A name that is the name of a schema obop knows is never read as an alias (the
            // `bad_name` branch below does not ask): the statement `WITH public AS (...) DELETE
            // FROM public.t` names the schema `public`.
            let is_alias = defined_elsewhere(t, i, &q);
            // A declared import (D99 Decision 17): `mod_<exporter>._v<N>_<name>`, read only.
            let next = t.get(i + 2).and_then(name_of);
            let import = q.starts_with("mod_")
                && next
                    .as_deref()
                    .is_some_and(|v| c.imports.iter().any(|(s, w)| *s == q && w == v));
            if import {
                if let Some(why) = import_misuse(t, i) {
                    c.add(
                        tok.line,
                        "import-write",
                        format!(
                            "{q}.{} is an import of another module: {why}",
                            next.unwrap_or_default()
                        ),
                    );
                }
            } else if bad_name {
                let looks_like_export =
                    q.starts_with("mod_") && next.as_deref().is_some_and(|v| v.starts_with("_v"));
                if looks_like_export {
                    c.add(
                        tok.line,
                        "outside-schema",
                        format!(
                            "{q}.{} is not a declared import of this module: another module's view is read only when this module declares it in NativeModule::sql_imports (D99 Decision 17)",
                            next.unwrap_or_default()
                        ),
                    );
                } else {
                    c.add(
                        tok.line,
                        "outside-schema",
                        format!("the schema {q:?} is not the module's own: write {{schema}}"),
                    );
                }
            } else if !is_alias && !matches!(q.as_str(), "new" | "old" | "excluded") {
                c.add(
                    tok.line,
                    "outside-schema",
                    format!("{q:?} is not the module's own schema: every table, index, view and function of a step is written {{schema}}.name (a name qualified with something that the statement does not define is a schema, wherever it stands)"),
                );
            }
        }
    }
}

/// The word `reset` at `i` is a name (a column or a variable) and not the statement: it is
/// followed by `=` or a dot, or follows a dot.
fn reset_is_a_name(t: &[Tok], i: usize) -> bool {
    sym(t, i + 1, '=') || sym(t, i + 1, '.') || (i > 0 && sym(t, i - 1, '.'))
}

/// The names that a `GET DIAGNOSTICS` statement of PL/pgSQL reads, the ones that start with `pg_`.
const DIAGNOSTICS_ITEMS: [&str; 6] = [
    "pg_context",
    "pg_routine_oid",
    "pg_datatype_name",
    "pg_exception_detail",
    "pg_exception_hint",
    "pg_exception_context",
];

/// The word at `i` is the item of `GET [CURRENT | STACKED] DIAGNOSTICS var = item, ...` and not a
/// name of the server's catalogue: one of the six items above, straight after the `=` of an item
/// of such a statement. (The same word anywhere else is the catalogue's.)
fn get_diagnostics_item(t: &[Tok], i: usize) -> bool {
    let is_item = matches!(&t[i].t, T::Word(w) if DIAGNOSTICS_ITEMS.contains(&w.as_str()));
    if !is_item || i == 0 || !sym(t, i - 1, '=') {
        return false;
    }
    let Some(start) = (0..=i).rev().find(|&k| at_statement_start(t, k)) else {
        return false;
    };
    word(t, start, "get")
        && (word(t, start + 1, "diagnostics")
            || ((word(t, start + 1, "current") || word(t, start + 1, "stacked"))
                && word(t, start + 2, "diagnostics")))
        && !t[start..i].iter().any(|x| x.t == T::Sym(';'))
}

/// A call of `set_config` (D99 Decision 11, amended): `set_config('mod_<id>.<name>', value, true)`
/// and nothing else. The setting is one of the module's own (its name starts with the module's
/// schema name and a dot, so it cannot be a built-in setting such as `role`, `search_path` or
/// `statement_timeout`, or a setting of obop such as `obop.ctx`), it is a plain literal (a name
/// that is built at run time could be any name), and the third argument is the word `true`, so the
/// value lasts to the end of the transaction and never leaks to the next user of a pooled
/// connection. The value may be any expression: its words are read like all the others.
fn check_set_config(c: &mut Ctx, t: &[Tok], i: usize) {
    let line = t[i].line;
    let Some(module) = c.module else {
        c.add(
            line,
            "outside-schema",
            "set_config is refused: it changes a setting, and this text was linted without a module, so there is no namespace of its own to allow",
        );
        return;
    };
    if i > 0 && sym(t, i - 1, '.') {
        c.add(
            line,
            "outside-schema",
            "set_config written with a schema in front of it is not the server's function: write set_config('mod_<id>.<name>', value, true)",
        );
        return;
    }
    if !sym(t, i + 1, '(') {
        c.add(
            line,
            "setting",
            "set_config is allowed only as a call: set_config('mod_<id>.<name>', value, true)",
        );
        return;
    }
    // The arguments: split at the commas that are not inside brackets.
    let mut depth = 0i32;
    let mut args: Vec<(usize, usize)> = Vec::new();
    let mut from = i + 2;
    let mut closed = false;
    for (k, x) in t.iter().enumerate().skip(i + 1) {
        match x.t {
            T::Sym('(' | '[') => depth += 1,
            T::Sym(')' | ']') => {
                depth -= 1;
                if depth == 0 {
                    args.push((from, k));
                    closed = true;
                    break;
                }
            }
            T::Sym(',') if depth == 1 => {
                args.push((from, k));
                from = k + 1;
            }
            _ => {}
        }
    }
    if !closed || args.len() != 3 || args.iter().any(|&(a, b)| a == b) {
        c.add(
            line,
            "setting",
            "set_config takes three arguments, none of them empty: set_config('mod_<id>.<name>', value, true)",
        );
        return;
    }
    let (n0, n1) = args[0];
    match (n1 - n0, t.get(n0).map(|x| &x.t)) {
        (1, Some(T::Str(name))) => {
            if !is_own_setting(module, name) {
                c.add(
                    t[n0].line,
                    "outside-schema",
                    format!(
                        "the setting {name:?} is not the module's own: a step may set only settings named mod_{module}.<name> (letters, digits and underscores), because every other name is a setting of the server or of obop"
                    ),
                );
            }
        }
        _ => c.add(
            t[n0].line,
            "setting",
            "the name of the setting is a plain string literal ('mod_<id>.<name>'): a name that is worked out at run time could be any setting",
        ),
    }
    let (s0, s1) = args[2];
    if !(s1 - s0 == 1 && word(t, s0, "true")) {
        c.add(
            t[s0].line,
            "setting",
            "the third argument of set_config is the word true: the value then ends with the transaction; false would last as long as the connection and reach the next caller",
        );
    }
}

/// A `SET [LOCAL | SESSION] name ...` of a function: the clause in its header (`header`), or a
/// statement in its body.
///
/// The clause in the header ends with the function. A statement in the body ends with the
/// transaction only when it says `LOCAL`: a plain `SET` or `SET SESSION` lasts as long as the
/// connection, and the next caller of a pooled connection would start with it, so the body must
/// say `SET LOCAL` (as `set_config` must say `true`).
///
/// The built-in settings are otherwise free (a function may say `SET timezone = 'UTC'`: it gives
/// no right to anything), except the ones that hand out rights or switch off what the database
/// enforces: `role`, `session_authorization` and `session_replication_role`. A setting with a
/// dot in its name belongs to somebody (`obop.ctx`, `mod_<id>.<name>`): a function sets one with
/// `set_config('mod_<id>.<name>', value, true)`, which says whose it is and that it ends with the
/// transaction, and with nothing else.
fn check_set_clause(c: &mut Ctx, t: &[Tok], i: usize, header: bool) {
    let mut j = i + 1;
    let mut local = false;
    while word(t, j, "local") || (word(t, j, "session") && !word(t, j + 1, "authorization")) {
        local = word(t, j, "local");
        j += 1;
    }
    let Some(first) = t.get(j).and_then(name_of) else {
        return;
    };
    let mut name = first;
    let mut k = j;
    while sym(t, k + 1, '.')
        && let Some(part) = t.get(k + 2).and_then(name_of)
    {
        name.push('.');
        name.push_str(&part);
        k += 2;
    }
    let line = t[i].line;
    if name == "role" || name == "session_authorization" || word(t, j, "session") {
        // A statement of a body is read for these in `check_references`, quoted or not.
        if header {
            c.add(
                line,
                "role-change",
                "SET ROLE and SET SESSION AUTHORIZATION change who the function runs as",
            );
        }
    } else if name == "session_replication_role" {
        c.add(
            line,
            "setting",
            "session_replication_role switches off the triggers, the rules and the foreign keys that the database enforces",
        );
    } else if name == "standard_conforming_strings" {
        c.add(
            line,
            "setting",
            format!("{name} changes how the server reads a backslash in a string, which the lint reads as the server does with the default"),
        );
    } else if name.contains('.') {
        c.add(
            line,
            "setting",
            format!(
                "SET {name} names a setting that is somebody's own: write set_config('mod_<id>.<name>', value, true) for the module's own setting, which no other name may be"
            ),
        );
    } else if !header && !local && name != "search_path" {
        // (`search_path` has its own rule, in `check_references`.)
        c.add(
            line,
            "setting",
            format!(
                "SET {name} in a function body lasts as long as the connection and reaches the next caller of it: write SET LOCAL {name}, which ends with the transaction, or put the SET clause in the function's header"
            ),
        );
    }
}

/// `mod_<module>.<name>` (the server folds the case of a setting's name, so the lint does too),
/// with a name of letters, digits and underscores that does not start with a digit.
fn is_own_setting(module: &str, name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.strip_prefix(&format!("mod_{module}."))
        .is_some_and(|rest| {
            rest.starts_with(|c: char| c.is_ascii_lowercase() || c == '_')
                && rest
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        })
}

/// The statement of a function body that starts at `i`: grants, role changes and objects that
/// are not the module's tables are refused as they are at the top of a step.
fn check_body_statement(c: &mut Ctx, t: &[Tok], i: usize) {
    let line = t[i].line;
    let Some(Tok {
        t: T::Word(first), ..
    }) = t.get(i)
    else {
        return;
    };
    match first.as_str() {
        "grant" | "revoke" | "reassign" => c.add(
            line,
            "grant",
            format!("{}: {}", first.to_uppercase(), why_not("grant")),
        ),
        "create" | "alter" | "drop" => {
            let after = (i + 1..t.len().min(i + 5)).find(|&k| {
                !(words(t, k, &["or", "replace"])
                    || word(t, k, "or")
                    || word(t, k, "replace")
                    || word(t, k, "unique")
                    || word(t, k, "unlogged")
                    || word(t, k, "constraint"))
            });
            let ok = after.is_some_and(|k| {
                let allowed: &[&str] = if first == "alter" {
                    &["table", "index", "sequence"]
                } else {
                    &[
                        "table",
                        "index",
                        "view",
                        "sequence",
                        "trigger",
                        "function",
                        "procedure",
                        "type",
                    ]
                };
                allowed.iter().any(|a| word(t, k, a)) || words(t, k, &["materialized", "view"])
            });
            if !ok {
                c.add(
                    line,
                    "role-change",
                    format!(
                        "{} in a function body: a body may create, change and drop only the kinds of object a step may (roles, schemas, extensions and the like are not among them)",
                        first.to_uppercase()
                    ),
                );
            }
        }
        // `SET`, `RESET` and `COPY` are read elsewhere (role, search path, copy); a body runs none
        // of these.
        "import" | "security" | "do" | "listen" | "notify" | "unlisten" | "vacuum" | "cluster"
        | "checkpoint" | "lock" | "prepare" | "deallocate" | "discard" => c.add(
            line,
            "statement-kind",
            format!(
                "{} in a function body: {}",
                first.to_uppercase(),
                why_not(first)
            ),
        ),
        _ => {}
    }
}

/// The word that starts the statement the token `i` is in.
fn statement_verb(t: &[Tok], i: usize) -> Option<&str> {
    let mut j = i;
    while j > 0 && !at_statement_start(t, j) {
        j -= 1;
    }
    match t.get(j).map(|x| &x.t) {
        Some(T::Word(w)) => Some(w.as_str()),
        _ => None,
    }
}

/// A name that starts with `_own_` at token `i`, however it is written (D99 Decision 18). It is
/// either one of the module's declared reads, which a statement may read and nothing more, or it
/// is refused by name. What the lint looks at is the name, and not how it is qualified: a step
/// runs as the owner role, which owns the typed table, and the view is a simple view that PostgreSQL
/// would let a write go through, so the lint may not leave a way of naming it unread. (The
/// database holds the same line for what the lint cannot see: see `obop-storage`, `modread`.)
fn check_own_view(c: &mut Ctx, t: &[Tok], i: usize, name: &str) {
    let line = t[i].line;
    // Where the name starts as written: `a.b._own_x` starts at `a`.
    let mut s = i;
    while s >= 2 && sym(t, s - 1, '.') && (name_of(&t[s - 2]).is_some() || t[s - 2].t == T::Schema)
    {
        s -= 2;
    }
    let shown: String = t[s..=i]
        .iter()
        .map(|x| match &x.t {
            T::Schema => "{schema}".to_string(),
            T::Sym(c) => c.to_string(),
            _ => name_of(x).unwrap_or_default(),
        })
        .collect();
    let declared = c
        .imports
        .iter()
        .any(|(sch, w)| sch == SELF_SCHEMA && w == name);
    if !declared {
        c.add(
            line,
            "outside-schema",
            format!(
                "{shown} is not a declared read of this module: obop makes the views `_own_<model>` from NativeModule::sql_reads (D99 Decision 18), and the prefix is reserved"
            ),
        );
        return;
    }
    if s != i && !(s + 2 == i && t[s].t == T::Schema) {
        c.add(
            line,
            "outside-schema",
            format!(
                "{shown}: the read view of a typed model is in the module's own schema: write {{schema}}.{name}, or {name} alone"
            ),
        );
    }
    if let Some(why) = own_view_misuse(t, s, i) {
        c.add(
            line,
            "import-write",
            format!("{shown} is obop's read view of a typed model: {why}"),
        );
    } else if let Some(lock) = row_lock_in_statement(t, s) {
        c.add(
            line,
            "row-lock",
            format!(
                "{shown} is obop's read view of a typed model, and the statement locks rows ({lock}): a lock on the view locks the rows of the typed table for the rest of the transaction and holds up the model's own commands. Read without the locking clause"
            ),
        );
    }
}

/// A row-locking clause (`FOR UPDATE`, `FOR NO KEY UPDATE`, `FOR SHARE`, `FOR KEY SHARE`) in the
/// statement that the token `s` is in, in the words as written. (`FOR` of a loop or of a trigger
/// is followed by something else.) Any such clause counts, whatever it says after `OF`: a statement
/// that reads the view and locks something is not read-only.
fn row_lock_in_statement(t: &[Tok], s: usize) -> Option<String> {
    let mut from = s;
    while from > 0 && !at_statement_start(t, from) {
        from -= 1;
    }
    let to = (s..t.len()).find(|&k| sym(t, k, ';')).unwrap_or(t.len());
    (from..to).find_map(|k| {
        if !word(t, k, "for") {
            return None;
        }
        [
            &["update"][..],
            &["share"][..],
            &["no", "key", "update"][..],
            &["key", "share"][..],
        ]
        .iter()
        .find(|w| words(t, k + 1, w))
        .map(|w| format!("FOR {}", w.join(" ").to_uppercase()))
    })
}

/// Why the read view named at tokens `s..=i` may not be used where it is; `None` when the use is
/// a read. The view is read in `FROM`, `JOIN` and `USING` (and as a column's qualifier,
/// `_own_x.id`, and as a row type, `_own_x%ROWTYPE`, `SETOF _own_x`), and nowhere else: every
/// other place a relation can be named is a write, a change of the view or a way around it
/// (`INSERT INTO`, `UPDATE`, `DELETE FROM`, `MERGE INTO`, `ONLY`, `TRUNCATE`, `TABLE`, `ON` of a
/// trigger, a policy or an index, `REFERENCES`, `LIKE`, `INHERITS`, `TO` of a rule, and the
/// statements that name an object to change it). It is a list of what is allowed.
fn own_view_misuse(t: &[Tok], s: usize, i: usize) -> Option<&'static str> {
    const READ_ONLY: &str = "it is read with SELECT, and only read (after FROM, JOIN or USING): to change the records of the model use the model's commands, and keep what the module writes itself in a table of {schema}";
    if matches!(
        statement_verb(t, s),
        Some(
            "drop"
                | "alter"
                | "comment"
                | "analyze"
                | "reindex"
                | "truncate"
                | "grant"
                | "revoke"
                | "copy"
                | "lock"
                | "vacuum"
                | "cluster"
                | "refresh"
                | "security"
                | "reassign"
                | "import"
        )
    ) {
        return Some(
            "DROP, ALTER, COMMENT, GRANT, REVOKE, TRUNCATE, COPY and the like name only objects of the module's own schema: obop makes and changes this view, and a step never does",
        );
    }
    // A column's qualifier (`_own_x.id`) or a row type.
    if sym(t, i + 1, '.') || (sym(t, i + 1, '%') && word(t, i + 2, "rowtype")) {
        return None;
    }
    let mut p = s;
    if p >= 1 && word(t, p - 1, "only") {
        p -= 1;
    }
    let mut q = p;
    while q >= 1 && sym(t, q - 1, '(') {
        q -= 1;
    }
    let Some(prev) = q.checked_sub(1).map(|k| &t[k].t) else {
        return Some(READ_ONLY);
    };
    let read = match prev {
        T::Word(w) => match w.as_str() {
            "from" => !(q >= 2 && word(t, q - 2, "delete")),
            "join" | "using" | "lateral" | "setof" => true,
            _ => false,
        },
        T::Sym(',') => in_from_list(t, q - 1),
        _ => false,
    };
    if read { None } else { Some(READ_ONLY) }
}

/// The comma at `comma` is in the list of a `FROM`, a `JOIN ... ON ...,` or a `USING`: walking
/// back at the same bracket depth finds one of those words before it finds a word that starts a
/// list of something else.
fn in_from_list(t: &[Tok], comma: usize) -> bool {
    let mut depth = 0i32;
    for k in (0..comma).rev() {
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
                | "having" | "into" | "update" | "insert" | "delete" | "table" | "with"
                | "limit" | "union" | "intersect" | "except" => return false,
                _ => {}
            },
            _ => {}
        }
    }
    false
}

/// A string that names the view of a typed model: `'_own_x'`, `'INSERT INTO _own_x ...'`. The
/// lint does not read a string as SQL, and a statement built from one (`EXECUTE format(..., '_own_x')`
/// in a function body) would write the view as the owner role. The name must stand in the statement,
/// where it is read, so a string that holds it as a word (not as the tail of another word, as in
/// `my_own_thing`) is refused. A string built in pieces gets past this; the database holds that line
/// (`obop-storage`, `modread`: the owner role holds no write right on the view).
fn check_own_strings(c: &mut Ctx, t: &[Tok]) {
    for tok in t {
        if let T::Str(s) = &tok.t
            && names_own_view(s)
        {
            c.add(
                tok.line,
                "import-write",
                "a string names the read view of a typed model (`_own_...`): a string is not read as SQL by this check, and a statement built from it could write the view; name the view in the statement itself, where it is read, and only read",
            );
        }
    }
}

fn names_own_view(s: &str) -> bool {
    let l = s.to_lowercase();
    let b = l.as_bytes();
    let mut from = 0;
    while let Some(p) = l[from..].find(OWN_PREFIX) {
        let at = from + p;
        if at == 0 || !(b[at - 1].is_ascii_alphanumeric() || b[at - 1] == b'_' || b[at - 1] == b'$')
        {
            return true;
        }
        from = at + 1;
    }
    false
}

/// Why the import named at token `i` (the schema) may not be used where it is: the other module's
/// view is for reading, and a grant of `SELECT` is all its owner gives. `None` when the use is a
/// read.
fn import_misuse(t: &[Tok], i: usize) -> Option<&'static str> {
    if matches!(
        statement_verb(t, i),
        Some("drop" | "alter" | "comment" | "analyze" | "reindex" | "truncate")
    ) {
        return Some(
            "DROP, ALTER, COMMENT, ANALYZE, REINDEX and TRUNCATE name only objects of the module's own schema",
        );
    }
    let column_use = sym(t, i + 3, '.');
    let prev = i.checked_sub(1).map(|k| &t[k].t);
    match prev {
        Some(T::Word(w)) => match w.as_str() {
            "into" | "update" | "table" | "only" | "trigger" | "index" | "view" | "sequence"
            | "type" | "function" | "procedure" | "references" | "like" | "inherits" | "exists"
            | "truncate" | "of" | "partition" => {
                Some("it is read with SELECT, and only read: it is not made, changed or named here")
            }
            "on" if !column_use => {
                Some("it is read with SELECT, and only read: no trigger or index is made on it")
            }
            "from" if i >= 2 && word(t, i - 2, "delete") => {
                Some("it is read with SELECT, and only read: nothing is deleted from it")
            }
            _ => None,
        },
        _ => None,
    }
}

/// Words after which a name is a relation, a column or a value, not an alias.
const NOT_ALIAS_AFTER: [&str; 38] = [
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
    "of",
    "partition",
];

/// Words after which a bare name is a table of the search path (`FROM tag`, `UPDATE tag`): the
/// name is then the table, and `tag.item` is its column.
const BARE_TABLE_AFTER: [&str; 6] = ["from", "join", "into", "update", "only", "using"];

/// The name occurs in the text as something the text itself defines and that is not a qualifier:
/// an alias (`AS a`, or a name after a table's name), a table named `{schema}.name` or a bare
/// `FROM name`, a name of a common table expression, a variable declared in a `DECLARE` section,
/// a block label (`<<outer>>`) or a subquery's alias. The caller never asks it for a name of a
/// schema that obop knows (`public`, `pg_*`, `mod_*`, `obop*`): those are read as schemas wherever
/// they stand.
fn defined_elsewhere(t: &[Tok], at: usize, q: &str) -> bool {
    t.iter().enumerate().any(|(i, x)| {
        if i == at || i == 0 || name_of(x).as_deref() != Some(q) || sym(t, i + 1, '.') {
            return false;
        }
        match &t[i - 1].t {
            T::Word(w) if BARE_TABLE_AFTER.contains(&w.as_str()) => true,
            T::Word(w) => w == "as" || !NOT_ALIAS_AFTER.contains(&w.as_str()),
            T::Ident(_) | T::Sym(')') => true,
            T::Sym('.') => i >= 2 && t[i - 2].t == T::Schema,
            // `<<outer>>` is a label, and `a int; r record;` declares a variable: a name that
            // follows a `;` and is followed by a type is a declaration.
            T::Sym('<') => true,
            // `WITH a AS (...), y AS (...)`: a common table expression after a comma.
            T::Sym(',') => {
                word(t, i + 1, "as")
                    && (sym(t, i + 2, '(')
                        || word(t, i + 2, "materialized")
                        || words(t, i + 2, &["not", "materialized"]))
            }
            T::Sym(';') => t
                .get(i + 1)
                .is_some_and(|n| name_of(n).is_some() || n.t == T::Schema),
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

/// The statement that starts at token `s` is `CREATE [OR REPLACE] [CONSTRAINT] TRIGGER`.
fn starts_create_trigger(t: &[Tok], s: usize) -> bool {
    if !word(t, s, "create") {
        return false;
    }
    let mut k = s + 1;
    if words(t, k, &["or", "replace"]) {
        k += 2;
    }
    if word(t, k, "constraint") {
        k += 1;
    }
    word(t, k, "trigger")
}

/// The `EXECUTE` at token `i` is the last clause of a `CREATE TRIGGER`: `EXECUTE FUNCTION f(...)`
/// or `EXECUTE PROCEDURE f(...)`, which names a function and does not run text. Only that.
/// `function` and `procedure` are ordinary names in PL/pgSQL (`DECLARE function text; ... EXECUTE
/// function;` runs the text in the variable), so the two words alone prove nothing. The statement
/// the `EXECUTE` is in must be a `CREATE TRIGGER` (read from where that statement starts: the
/// start of the text for a statement of a step, the nearest start of a statement in a function
/// body), and the words must be followed by the name of a function, written `name` or
/// `{schema}.name`, and an opening bracket.
fn is_trigger_clause(t: &[Tok], i: usize, body: bool) -> bool {
    if !(word(t, i + 1, "function") || word(t, i + 1, "procedure")) {
        return false;
    }
    let mut s = i;
    if body {
        while s > 0 && !at_statement_start(t, s) {
            s -= 1;
        }
    } else {
        s = 0;
    }
    if !starts_create_trigger(t, s) {
        return false;
    }
    let is_name = |k: usize| {
        t.get(k)
            .is_some_and(|x| name_of(x).is_some() || x.t == T::Schema)
    };
    let mut k = i + 2;
    if !is_name(k) {
        return false;
    }
    while sym(t, k + 1, '.') && is_name(k + 2) {
        k += 2;
    }
    sym(t, k + 1, '(')
}

/// The functions whose name the lint trusts in a call: `format` (in `EXECUTE format(...)`) and
/// `set_config` (the setting of the module's own). A function of the module's schema with one of
/// these names and a signature that fits the call better than the server's own is called in its
/// place (a function of the server in `pg_catalog` is found first only when the signatures are the
/// same), so a function of that name is refused wherever it is made.
const TRUSTED_FUNCTIONS: [(&str, &str, &str); 2] = [
    (
        "format",
        "dynamic-sql",
        "the lint trusts the name format in EXECUTE format('template', ...): a function of the module's schema with that name and a signature that fits a call better than the server's is called instead, and would hand any text to EXECUTE",
    ),
    (
        "set_config",
        "setting",
        "the lint trusts the name set_config in set_config('mod_<id>.<name>', value, true): a function of the module's schema with that name could be called instead",
    ),
];

/// A `CREATE [OR REPLACE] FUNCTION|PROCEDURE name` at token `i`: the index of the name's last part
/// and the name, `{schema}.f`, `f` or any other qualified form (the lint refuses the others
/// elsewhere).
fn created_function_name(t: &[Tok], i: usize) -> Option<(usize, String)> {
    if !word(t, i, "create") {
        return None;
    }
    let mut k = i + 1;
    if words(t, k, &["or", "replace"]) {
        k += 2;
    }
    if !(word(t, k, "function") || word(t, k, "procedure")) {
        return None;
    }
    k += 1;
    while t.get(k).is_some_and(|x| x.t == T::Schema) && sym(t, k + 1, '.') {
        k += 2;
    }
    let mut name = name_of(t.get(k)?)?;
    while sym(t, k + 1, '.') {
        k += 2;
        name = name_of(t.get(k)?)?;
    }
    Some((k, name))
}

/// The template of an `EXECUTE format` with each `%I` and `%L` (and `%1$I`, `%1$L`) replaced by a
/// marker character that is a token of its own (`\u{1}` for `%I`, `\u{2}` for `%L`), and how many
/// placeholders there were.
fn mark_placeholders(tpl: &str) -> (String, usize) {
    let c: Vec<char> = tpl.chars().collect();
    let mut out = String::new();
    let mut n = 0;
    let mut i = 0;
    while i < c.len() {
        if c[i] != '%' {
            out.push(c[i]);
            i += 1;
            continue;
        }
        i += 1;
        match c.get(i) {
            Some('%') => {
                out.push('%');
                i += 1;
            }
            Some(k @ ('I' | 'L')) => {
                out.push(if *k == 'I' { '\u{1}' } else { '\u{2}' });
                n += 1;
                i += 1;
            }
            Some(d) if d.is_ascii_digit() => {
                let mut j = i;
                while c.get(j).is_some_and(char::is_ascii_digit) {
                    j += 1;
                }
                match (c.get(j), c.get(j + 1)) {
                    (Some('$'), Some(k @ ('I' | 'L'))) => {
                        out.push(if *k == 'I' { '\u{1}' } else { '\u{2}' });
                        n += 1;
                        i = j + 2;
                    }
                    _ => out.push('%'),
                }
            }
            _ => out.push('%'),
        }
    }
    (out, n)
}

/// The words that a statement of a template with a placeholder may start with.
const TEMPLATE_VERBS: [&str; 13] = [
    "select", "insert", "update", "delete", "with", "create", "alter", "drop", "truncate",
    "comment", "refresh", "analyze", "reindex",
];

/// The words after which a placeholder (`%I` or `%L`) may stand: each of them is followed by a name
/// or a value and by nothing else. The positions that a template is allowed to use are exactly
/// these words and the symbols below (D99 Decision 18 (n) lists them; the docs print them).
const PLACEHOLDER_AFTER_WORD: [&str; 45] = [
    "from",
    "into",
    "update",
    "join",
    "table",
    "only",
    "index",
    "view",
    "sequence",
    "column",
    "constraint",
    "exists",
    "set",
    "where",
    "and",
    "or",
    "not",
    "by",
    "select",
    "distinct",
    "in",
    "is",
    "like",
    "then",
    "else",
    "when",
    "case",
    "values",
    "returning",
    "using",
    "type",
    "trigger",
    "on",
    "references",
    "limit",
    "offset",
    "partition",
    "of",
    "as",
    // Widened in round 5: ordinary maintenance statements that main accepted.
    "default",
    "to",
    "between",
    "ilike",
    "with",
    "escape",
];

/// More words, after which a `%L` (a value, which is always a quoted literal) may stand and a `%I`
/// may not: a typed literal (`DATE %L`, `INTERVAL %L`), `AT TIME ZONE %L`, `FOR %L` (of `SUBSTRING`).
const LITERAL_AFTER_WORD: [&str; 6] = ["date", "time", "timestamp", "interval", "zone", "for"];

/// The words after which a bare `%I` is a relation that an unqualified name would look for in the
/// implicit `pg_catalog` first (`FROM %I` with the argument `pg_authid`): the placeholder is
/// written `{schema}.%I` after each of them. A statement that makes the object (`CREATE TABLE
/// %I`) puts it in the first schema of the path, which is the module's own, so a `CREATE` is let
/// off after the words that name what it makes.
const RELATION_BEFORE_PLACEHOLDER: [&str; 12] = [
    "from",
    "join",
    "into",
    "update",
    "only",
    "on",
    "references",
    "table",
    "view",
    "sequence",
    "index",
    "exists",
];

/// The words after which a placeholder may be followed by a bracket: the name of a table, a view,
/// an index or a type, and the list of its columns. After any other word or symbol a name that is
/// followed by a bracket is a call of a function, whose name an argument would say (and the lint
/// reads the names of the functions it refuses, not the names that are built).
const NAME_THEN_BRACKET_AFTER: [&str; 7] =
    ["into", "table", "on", "index", "view", "type", "exists"];

/// The symbols after which a placeholder may stand.
const PLACEHOLDER_AFTER_SYM: [char; 21] = [
    ',', '(', '.', '=', '<', '>', '+', '-', '*', '/', '|', ':', '[', '~', '!', '@', '#', '^', '&',
    '%', '?',
];

/// Where the placeholders of a template stand. `%I` makes a name by `quote_ident`, which leaves a
/// word of the language unquoted when it is not a reserved one (`drop`, `rule`, `alter`, `revoke`,
/// `do`, `set`, `delete`, `truncate` and many more stay as they are), and `%L` makes a string
/// literal. A placeholder in a place where the language expects a name or a value gets one. A
/// placeholder anywhere else would let an argument say a word of the statement (`format('%I %L',
/// 'do', '...')` is `do '...'`, a block of any text), or end a string, a quoted name or a comment
/// of the template (an argument with a quote in it), so the lint refuses it. The template says
/// what the statement is: it starts with a word that is not a placeholder, and each placeholder
/// follows a word or a symbol that expects a name or a value.
fn check_template_places(c: &mut Ctx, tk: &[Tok], count: usize, line: usize) {
    let is_marker = |x: &Tok| matches!(x.t, T::Sym('\u{1}' | '\u{2}'));
    let standing = tk.iter().filter(|x| is_marker(x)).count();
    if standing != count {
        c.add(
            line,
            "dynamic-sql",
            "EXECUTE format: a %I or %L stands inside a string, a quoted name, a dollar-quoted text or a comment of the template: an argument with a quote in it would end that text and the rest would be read as SQL. Put each placeholder where a name or a value stands, outside any quote",
        );
        return;
    }
    let mut from = 0;
    let mut spoken = false;
    for (k, x) in tk.iter().enumerate() {
        if matches!(x.t, T::Sym(';')) {
            from = k + 1;
            spoken = false;
            continue;
        }
        if !is_marker(x) {
            continue;
        }
        let verb = match tk.get(from).map(|y| &y.t) {
            Some(T::Word(w)) => Some(w.as_str()),
            _ => None,
        };
        let verb_ok = verb.is_some_and(|w| TEMPLATE_VERBS.contains(&w));
        if !verb_ok && !spoken {
            spoken = true;
            c.add(
                line,
                "dynamic-sql",
                "EXECUTE format: a statement of a template with a %I or %L starts with SELECT, INSERT, UPDATE, DELETE, WITH, CREATE, ALTER, DROP, TRUNCATE, COMMENT, REFRESH, ANALYZE or REINDEX written out: a statement that starts with a placeholder, or with another word, would let an argument say what the statement is",
            );
        }
        // A placeholder that stands for a schema (or an alias): `%I.%I`, `%1$I.%2$I`. The lint
        // reads the name of a schema where it is written, and a built one is not written: an
        // argument 'public' would name the typed table's schema. The schema is written out.
        if sym(tk, k + 1, '.') {
            c.add(
                line,
                "outside-schema",
                "EXECUTE format: a %I or %L before a dot stands for a schema or an alias, and the lint reads the name of a schema where it is written, not where it is built (`%I.%I` and `%1$I.%2$I` could name any schema): write {schema}.%I",
            );
        }
        let place_ok = k > from
            && match &tk[k - 1].t {
                // `ALTER TABLE t SET %I public` is `SET SCHEMA public` when the argument is
                // 'schema' (quote_ident leaves that word bare): after an ALTER the placeholder
                // does not follow SET. In an UPDATE it names the column.
                T::Word(w) if w == "set" && verb == Some("alter") => false,
                // `COMMENT ON %I t IS ...` with the argument 'schema' is `COMMENT ON schema t`:
                // after COMMENT the object's kind is written out.
                T::Word(w) if w == "on" && verb == Some("comment") => false,
                T::Word(w) => {
                    PLACEHOLDER_AFTER_WORD.contains(&w.as_str())
                        || (matches!(tk[k].t, T::Sym('\u{2}'))
                            && LITERAL_AFTER_WORD.contains(&w.as_str()))
                }
                T::Sym(s) => PLACEHOLDER_AFTER_SYM.contains(s),
                _ => false,
            };
        if place_ok
            && matches!(tk[k].t, T::Sym('\u{1}'))
            && matches!(&tk[k - 1].t, T::Word(w) if RELATION_BEFORE_PLACEHOLDER.contains(&w.as_str())
                && !(verb == Some("create") && matches!(w.as_str(), "table" | "view" | "sequence" | "index" | "exists")))
        {
            c.add(
                line,
                "outside-schema",
                "EXECUTE format: a bare %I after FROM, JOIN, INTO, UPDATE, ONLY, ON, REFERENCES, TABLE, VIEW, SEQUENCE, INDEX or IF EXISTS is looked up through the implicit pg_catalog first, so an argument 'pg_authid' names a catalogue table that the lint refuses where it is written: write {schema}.%I",
            );
        }
        let calls = place_ok
            && matches!(tk[k].t, T::Sym('\u{1}'))
            && sym(tk, k + 1, '(')
            && !{
                // The word before the name, whatever the name is qualified with.
                let mut h = k - 1;
                while h >= 2 && matches!(tk[h].t, T::Sym('.')) {
                    h -= 2;
                }
                matches!(&tk[h].t, T::Word(w) if NAME_THEN_BRACKET_AFTER.contains(&w.as_str()))
            };
        if calls {
            c.add(
                line,
                "dynamic-sql",
                "EXECUTE format: a %I followed by a bracket, where the name is not a table, a view, an index or a type, is a call of a function whose name an argument says: the lint reads the names of the functions it refuses, and a built name is not read. Write the function's name in the template",
            );
        }
        if !place_ok {
            c.add(
                line,
                "dynamic-sql",
                "EXECUTE format: a %I or %L stands where a word of the statement can stand, and quote_ident leaves most words of the language as they are (an argument 'drop' makes the word drop): a placeholder follows FROM, INTO, UPDATE, JOIN, TABLE, SET, WHERE, AND, OR, a bracket, a comma, a dot or an operator, where a name or a value is expected",
            );
        }
    }
}

/// The template of an `EXECUTE format`, read as SQL. It is read from the text with each placeholder
/// marked (`mark_placeholders`, which knows the numbered forms `%1$I` and `%2$L` as it knows `%I`
/// and `%L`), never from the text as written: what is checked is what the server will get, with a
/// name or a literal where a placeholder stands.
///
/// A template that does not tokenize is refused. An unclosed comment, string, dollar-quoted text
/// or quoted name is closed by an argument (`format('DELETE FROM {schema}.t WHERE /* %L', 'x */
/// true; DELETE FROM other.t -- ')` is two statements), and nothing in it would be read.
fn check_template(c: &mut Ctx, tpl: &str, line: usize) {
    let (marked, count) = mark_placeholders(tpl);
    let tk = match tokenize(&marked) {
        Ok(tk) => tk,
        Err((_, why)) => {
            c.add(
                line,
                "dynamic-sql",
                format!(
                    "EXECUTE format: the template is not SQL the lint can read ({why}): a comment, a string, a dollar-quoted text or a quoted name that the template leaves open is closed by an argument, and the text after it is then a statement of the argument's own. Close each of them in the template"
                ),
            );
            return;
        }
    };
    if count > 0 {
        check_template_places(c, &tk, count, line);
    }
    // The template is SQL too: the name rules apply to what it names, with a name (`x`) or a
    // literal (`'x'`) where a placeholder stands.
    let text = marked.replace('\u{1}', "x").replace('\u{2}', "'x'");
    let Ok(inner) = tokenize(&text) else {
        c.add(
            line,
            "dynamic-sql",
            "EXECUTE format: the template is not SQL the lint can read",
        );
        return;
    };
    let mut sub = Vec::new();
    let mut cc = Ctx {
        statement: c.statement,
        problems: &mut sub,
        module: c.module,
        imports: c.imports,
    };
    check_references(&mut cc, &inner, true);
    // A function or a procedure made by the template has a body, and a body is read only where it
    // is written as the step's own text (`lint_body_text`): the body of one that the template
    // makes would run unread. Make the function in the step.
    for i in 0..inner.len() {
        if created_function_name(&inner, i).is_some() {
            cc.add(
                inner[i].line,
                "dynamic-sql",
                "CREATE FUNCTION and CREATE PROCEDURE are not made by a template: the body of such a function is read only where it is written in the step. Write the function as a statement of the step",
            );
        }
    }
    for mut p in sub {
        p.line = line;
        p.message = format!("in the EXECUTE format template: {}", p.message);
        c.problems.push(p);
    }
}

fn check_execute(c: &mut Ctx, t: &[Tok], body: bool) {
    for (i, tok) in t.iter().enumerate() {
        if !word(t, i, "execute") {
            continue;
        }
        // `CREATE TRIGGER ... EXECUTE FUNCTION f()` and `EXECUTE PROCEDURE f()` are not dynamic.
        // Nothing else that starts `EXECUTE function` or `EXECUTE procedure` is: in a function
        // body those are names of variables.
        if is_trigger_clause(t, i, body) {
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
            // The template is the literal and nothing joined to it: `format('a' || 'b', ...)`
            // would leave everything after the first piece unread.
            if !(sym(t, i + 4, ',') || sym(t, i + 4, ')')) {
                c.add(
                    tok.line,
                    "dynamic-sql",
                    "EXECUTE format: the template is one literal, with nothing joined to it (a template written in pieces is read in the first piece only)",
                );
            }
            check_template(c, tpl, tok.line);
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
        if word(t, i, "set") {
            check_set_clause(c, t, i, true);
        }
        // `RESET ALL` or `RESET search_path` in the header would undo the `SET search_path` clause
        // before it (the clauses are applied in the order written).
        if word(t, i, "reset") && !reset_is_a_name(t, i) {
            c.add(
                t[i].line,
                "setting",
                "RESET in the header of a function undoes the SET clauses before it: a function says SET search_path = {schema}, pg_temp and nothing else of that kind",
            );
        }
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
    // The language: plpgsql or sql. One `language` word only: a parameter named language, whose
    // type is called `sql`, would stand before the real clause and be read as it.
    let languages = (0..t.len()).filter(|&i| word(t, i, "language")).count();
    let lang = (0..t.len()).find(|&i| word(t, i, "language"));
    let ok = languages == 1
        && lang.is_some_and(|i| {
        matches!(t.get(i + 1).map(|x| &x.t), Some(T::Word(w)) if w == "plpgsql" || w == "sql")
            || matches!(t.get(i + 1).map(|x| &x.t), Some(T::Str(w)) if w.eq_ignore_ascii_case("plpgsql") || w.eq_ignore_ascii_case("sql"))
    });
    if !ok {
        c.add(
            line,
            "language",
            "a function has one LANGUAGE clause, plpgsql or sql: other languages run code the lint cannot read (a parameter or a column named language is refused too: rename it)",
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
        "insert" | "update" | "delete" | "comment" | "analyze" | "reindex" => true,
        // `WITH x AS (...) SELECT ...` is a SELECT whatever it has in front of it.
        "with" => matches!(main_verb(t), Some("insert" | "update" | "delete")),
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
            "with" => "statement-kind",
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
        let why = if first == "with" {
            "a WITH that ends in a SELECT (or VALUES, or TABLE) is a query: a step changes things, so the statement the WITH leads to is an INSERT, UPDATE or DELETE"
        } else {
            why_not(first)
        };
        c.add(line, rule, format!("{what}: {why}"));
    }
    // `CREATE TABLE ... AS <query>` makes a table and fills it in one statement. A restore
    // replays the statements that make objects and then loads the backup's rows (D99, S3a), so
    // such a table would hold the rows of the replay and then the backup's on top. An `AS` at the
    // top level of a CREATE TABLE is only ever that form (a generated column's `AS` is inside the
    // column list).
    if ok && first == "create" {
        let i = rest(1);
        if word(t, i, "table") {
            let mut depth = 0i32;
            let ctas = t.iter().skip(i + 1).any(|x| match &x.t {
                T::Sym('(') => {
                    depth += 1;
                    false
                }
                T::Sym(')') => {
                    depth -= 1;
                    false
                }
                T::Word(w) => depth == 0 && w == "as",
                _ => false,
            });
            if ctas {
                c.add(
                    line,
                    "create-table-as",
                    "CREATE TABLE ... AS copies rows, which a restore cannot replay: make the table with CREATE TABLE and fill it with INSERT ... SELECT",
                );
                return false;
            }
        }
    }
    ok
}

/// The verb of the statement itself: its first word, or for `WITH` the first of `select`,
/// `insert`, `update`, `delete`, `values` and `table` outside every bracket (the common table
/// expressions are in brackets).
fn main_verb(t: &[Tok]) -> Option<&str> {
    let Some(Tok {
        t: T::Word(first), ..
    }) = t.first()
    else {
        return None;
    };
    if first != "with" {
        return Some(first.as_str());
    }
    let mut depth = 0i32;
    for (k, x) in t.iter().enumerate().skip(1) {
        match &x.t {
            T::Sym('(') => depth += 1,
            T::Sym(')') => depth -= 1,
            T::Word(w)
                if depth == 0
                    && matches!(
                        w.as_str(),
                        "select" | "insert" | "update" | "delete" | "values" | "table"
                    )
                    // The name of a common table expression: `WITH update AS (...)`,
                    // `WITH RECURSIVE update(a) AS (...)`, `WITH a AS (...), update AS (...)`.
                    // `update` and `delete` are names the language lets a table or a
                    // column have.
                    && !(word(t, k - 1, "with") || word(t, k - 1, "recursive") || sym(t, k - 1, ',')) =>
            {
                return Some(w.as_str());
            }
            _ => {}
        }
    }
    None
}

/// Lint the text of one step, with no module named. On success, its statements; otherwise every
/// problem found. Without a module there is no namespace of its own, so every `set_config` is
/// refused (see [`lint_for`]).
pub fn lint(sql: &str, kind: SqlKind) -> Result<Vec<Statement>, Vec<Problem>> {
    lint_in(None, &[], sql, kind)
}

/// Lint the text of one step of the module `module` (its id, as in `mod_<id>`): the same rules as
/// [`lint`], and `set_config('mod_<id>.<name>', value, true)` is allowed (D99 Decision 11).
pub fn lint_for(module: &str, sql: &str, kind: SqlKind) -> Result<Vec<Statement>, Vec<Problem>> {
    lint_in(Some(module), &[], sql, kind)
}

/// [`lint_for`], and with the views of other modules that the module declared it imports (D99
/// Decision 17), each as the exporter's schema (`mod_<id>`) and the view (`_v<N>_<name>`): a name
/// qualified with exactly one of these is allowed, for reading. An import may not be the target of
/// `INSERT`, `UPDATE` or `DELETE`, of `CREATE`, `DROP`, `ALTER`, `COMMENT`, `ANALYZE`, `REINDEX` or
/// `TRUNCATE`, nor named by `REFERENCES`, `LIKE`, `INHERITS`, `ON` of a trigger or an index (rule
/// `import-write`). Any other name of another module's schema is refused, as before.
pub fn lint_linked(
    module: &str,
    imports: &[(String, String)],
    sql: &str,
    kind: SqlKind,
) -> Result<Vec<Statement>, Vec<Problem>> {
    lint_in(Some(module), imports, sql, kind)
}

/// A string constant as written (`raw`, with its prefix) that is an escape string (`E'...'`,
/// `U&'...'`) or has a backslash in it: a body in such a form is refused.
fn is_escape_text(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    lower.starts_with('e') || lower.starts_with("u&") || raw.contains('\\')
}

/// The text of a function body, read as SQL: its words, its `EXECUTE`s and its strings, and the
/// function that it makes in a dollar-quoted text or a string of its own (the words of that text
/// are read like the others, and its header like a function of the step). A dollar-quoted text of
/// another kind is a string: it may not name the read view of a typed model. Lines count from 1
/// at the first line of `body`.
fn lint_body_text(c: &mut Ctx, body: &str, depth: usize) {
    if depth > 4 {
        c.add(
            1,
            "syntax",
            "functions are made inside functions to a depth that the lint does not follow",
        );
        return;
    }
    let bt = match tokenize(body) {
        Ok(t) => t,
        Err((l, m)) => {
            c.add(l, "syntax", format!("in the body: {m}"));
            return;
        }
    };
    check_references(c, &bt, true);
    check_execute(c, &bt, true);
    check_own_strings(c, &bt);
    for (k, tok) in bt.iter().enumerate() {
        let text = match &tok.t {
            T::Body(b) => b.as_str(),
            T::Str(s) if k > 0 && word(&bt, k - 1, "as") => s.as_str(),
            _ => continue,
        };
        // The statement the text is in: a `CREATE FUNCTION` or `CREATE PROCEDURE`, or not.
        let mut from = k;
        while from > 0 && !at_statement_start(&bt, from) {
            from -= 1;
        }
        let makes_function = word(&bt, from, "create")
            && bt
                .iter()
                .skip(from)
                .take(5)
                .any(|x| matches!(&x.t, T::Word(w) if w == "function" || w == "procedure"));
        if !makes_function {
            if matches!(tok.t, T::Body(_)) && names_own_view(text) {
                check_own_strings(
                    c,
                    &[Tok {
                        t: T::Str(text.to_string()),
                        ..tok.clone()
                    }],
                );
            }
            continue;
        }
        let end = (k..bt.len())
            .find(|&j| sym(&bt, j, ';'))
            .unwrap_or(bt.len());
        check_function_header(c, &bt[from..end], bt[from].line);
        if matches!(tok.t, T::Str(_)) && is_escape_text(&body[tok.start..tok.end]) {
            c.add(
                tok.line,
                "escape-body",
                "a function body written as E'...', U&'...' or a string with a backslash is not allowed: write the body as a dollar-quoted text: AS $$ ... $$",
            );
        }
        let mut sub = Vec::new();
        {
            let mut cc = Ctx {
                statement: c.statement,
                problems: &mut sub,
                module: c.module,
                imports: c.imports,
            };
            lint_body_text(&mut cc, text, depth + 1);
        }
        for mut p in sub {
            p.line += tok.line - 1;
            c.problems.push(p);
        }
    }
}

fn lint_in(
    module: Option<&str>,
    imports: &[(String, String)],
    sql: &str,
    kind: SqlKind,
) -> Result<Vec<Statement>, Vec<Problem>> {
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
            module,
            imports,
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
        for (k, tok) in g.iter().enumerate() {
            let after_as = k > 0 && word(g, k - 1, "as");
            let inner = match &tok.t {
                T::Body(b) => Some(b.as_str()),
                T::Str(s)
                    if is_function
                        && g.iter().any(|x| matches!(&x.t, T::Word(w) if w == "as"))
                        && (after_as || s.contains(char::is_whitespace)) =>
                {
                    // A body written as a string of its own: a way to write a name or a keyword
                    // that the lint reads as the server does only if it decodes every escape. The
                    // lint decodes them, and refuses the forms all the same: a body is one more
                    // place where a lint that is one escape form behind is passed by every rule.
                    if is_escape_text(&sql[tok.start..tok.end]) {
                        c.add(
                            tok.line,
                            "escape-body",
                            "a function body written as E'...', U&'...' or a string with a backslash is not allowed: a name or a keyword can be written with an escape in it. Write the body as a dollar-quoted text: AS $$ ... $$",
                        );
                    }
                    Some(s.as_str())
                }
                _ => None,
            };
            let Some(body) = inner else {
                // A string literal: the lint does not read it as SQL, and it may not name the view
                // of a typed model (D99 Decision 18).
                check_own_strings(&mut c, std::slice::from_ref(tok));
                continue;
            };
            if !is_function {
                // A dollar-quoted text in a statement that is not a function: a literal.
                if names_own_view(body) {
                    check_own_strings(
                        &mut c,
                        &[Tok {
                            t: T::Str(body.to_string()),
                            ..tok.clone()
                        }],
                    );
                }
                continue;
            }
            let mut sub = Vec::new();
            {
                let mut cc = Ctx {
                    statement: n + 1,
                    problems: &mut sub,
                    module,
                    imports,
                };
                lint_body_text(&mut cc, body, 0);
            }
            for mut p in sub {
                p.line += tok.line - 1;
                c.problems.push(p);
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
        let writes_rows = matches!(
            main_verb(g),
            Some("insert" | "update" | "delete" | "refresh")
        );
        out.push(Statement {
            text: sql[start..end].to_string(),
            line,
            class: ddl::Class::None,
            writes_rows,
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
    // A statement that changes rows is safe to run again when the second run finds nothing left
    // to change. The lint cannot know that, but it can refuse the shapes that plainly are not.
    match main_verb(t) {
        Some("insert") => {
            let guarded = (0..t.len())
                .any(|i| words(t, i, &["on", "conflict"]) || words(t, i, &["not", "exists"]));
            if !guarded {
                c.add(
                    line,
                    "rerunnable",
                    "a SqlConcurrent step is resumed after an interruption and an INSERT would add its rows again: write ON CONFLICT DO NOTHING, or WHERE NOT EXISTS",
                );
            }
        }
        Some("update") => update_is_rerunnable(c, t, line),
        _ => {}
    }
    if (creates || drops || adds_column) && !has_if {
        c.add(
            line,
            "rerunnable",
            "a SqlConcurrent step is resumed after an interruption and its statements run again: write IF NOT EXISTS or IF EXISTS",
        );
    }
}

/// An `UPDATE` of a step that is resumed: it has a WHERE (so that a second run can find nothing
/// left to change), and no column is set from itself (`SET n = n + 1` counts twice).
fn update_is_rerunnable(c: &mut Ctx, t: &[Tok], line: usize) {
    let top = |i: usize| {
        let mut depth = 0i32;
        for x in &t[..i] {
            match &x.t {
                T::Sym('(') => depth += 1,
                T::Sym(')') => depth -= 1,
                _ => {}
            }
        }
        depth == 0
    };
    // Find the statement's own UPDATE (after any WITH) and its SET, WHERE and end.
    let Some(u) = (0..t.len()).find(|&i| word(t, i, "update") && top(i)) else {
        return;
    };
    let set = (u..t.len()).find(|&i| word(t, i, "set") && top(i));
    let end_of_set = set.and_then(|st| {
        (st + 1..t.len()).find(|&i| {
            top(i) && (word(t, i, "from") || word(t, i, "where") || word(t, i, "returning"))
        })
    });
    if !(u..t.len()).any(|i| word(t, i, "where") && top(i)) {
        c.add(
            line,
            "rerunnable",
            "a SqlConcurrent step is resumed after an interruption and an UPDATE without a WHERE would change every row again: say which rows are still to change (WHERE col IS NULL, or the like)",
        );
    }
    let Some(st) = set else { return };
    let stop = end_of_set.unwrap_or(t.len());
    // Split the SET list at the commas outside brackets: `col = expr`.
    let mut from = st + 1;
    let mut depth = 0i32;
    let mut parts: Vec<(usize, usize)> = Vec::new();
    for (i, x) in t.iter().enumerate().take(stop).skip(st + 1) {
        match &x.t {
            T::Sym('(') => depth += 1,
            T::Sym(')') => depth -= 1,
            T::Sym(',') if depth == 0 => {
                parts.push((from, i));
                from = i + 1;
            }
            _ => {}
        }
    }
    parts.push((from, stop));
    for (a, b) in parts {
        let Some(col) = t.get(a).and_then(name_of) else {
            continue;
        };
        if sym(t, a + 1, '=') && (a + 2..b).any(|k| name_of(&t[k]).as_deref() == Some(col.as_str()))
        {
            c.add(
                t[a].line,
                "rerunnable",
                format!("{col} is set from itself: a second run would change it again; set it from something that does not depend on its own value, with a WHERE that finds only the rows still to change"),
            );
        }
    }
}

/// The text of a step reduced to what a reviewer would call a change: comments, blank lines and
/// the white space between words do not count (the same idea as `ledger::normalise_source`, for
/// SQL). What is inside a string literal or a dollar-quoted body counts as it is written, line
/// breaks and indentation included: it is data.
pub fn normalise(sql: &str) -> String {
    match tokenize(sql) {
        Ok(toks) => {
            let mut out = String::new();
            for t in &toks {
                if !out.is_empty() {
                    out.push(' ');
                }
                out.push_str(&sql[t.start..t.end]);
            }
            out
        }
        // Text that is not SQL the lint can read is never stored (`lint` refuses it); what is
        // left to compare is the text itself.
        Err(_) => sql.to_string(),
    }
}
