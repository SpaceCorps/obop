//! D99 Decision 18, the third fix round: the lint reads a keyword the way the server does.
//!
//! Three things of the last review are tested here, each in a small named batch with plain
//! synthetic names (`alpha_item`, `x`, `t`):
//!
//! - `EXECUTE function` and `EXECUTE procedure` (a variable of that name runs its text);
//! - a carriage return alone ends a line for the server, so it ends a `--` comment and it is the
//!   line break between two string constants that make one, and every character outside ASCII is a
//!   letter of a name (a no-break space does not end a word);
//! - the ways of building a statement from pieces, each marked as the record marks it: refused by
//!   the lint, refused by the database (`modread_tests`), or passed (and then it is the owner
//!   role's own doing, which Decision 11 accepts).
//!
//! No server is needed here. The tests that run the same texts on `postgres:18` are in
//! `modread_tests` (this crate) and in `obop-storage`.

use crate::sqllint::{SELF_SCHEMA, SqlKind, lint_linked};

fn own() -> Vec<(String, String)> {
    vec![(SELF_SCHEMA.to_string(), "_own_alpha_item".to_string())]
}

/// The rules the lint names for `sql` (empty when it passes), as `[rule] message`.
fn found(sql: &str) -> Vec<String> {
    match lint_linked("alpha", &own(), sql, SqlKind::Sql) {
        Ok(_) => Vec::new(),
        Err(p) => p
            .iter()
            .map(|x| format!("[{}] line {}: {}", x.rule, x.line, x.message))
            .collect(),
    }
}

fn refused_with(what: &str, sql: &str, rules: &[&str]) {
    let all = found(sql);
    assert!(!all.is_empty(), "{what}: the lint passed it\n{sql:?}");
    let text = all.join(" | ");
    for r in rules {
        assert!(
            text.contains(&format!("[{r}]")),
            "{what}: no [{r}] in {text}\n{sql:?}"
        );
    }
}

fn passes(what: &str, sql: &str) {
    let all = found(sql);
    assert!(all.is_empty(), "{what}: {}\n{sql:?}", all.join(" | "));
}

const HEADER: &str = "CREATE FUNCTION {schema}.f() RETURNS void LANGUAGE plpgsql SET search_path = {schema}, pg_temp";

/// A function with `body` between BEGIN and END.
fn function(body: &str) -> String {
    format!("{HEADER} AS $$ BEGIN {body} END $$;")
}

/// A function with a DECLARE section.
fn with_vars(decl: &str, body: &str) -> String {
    format!("{HEADER} AS $$ DECLARE {decl} BEGIN {body} END $$;")
}

// ---- batch 1: EXECUTE function and EXECUTE procedure (finding 1) --------------------------------

#[test]
fn execute_function_and_execute_procedure_in_a_body_run_the_text_of_a_variable_and_are_refused() {
    // In PL/pgSQL `function` and `procedure` are names that a variable may have, so `EXECUTE
    // function;` runs the text in it. Measured on postgres:18 (round 3): a variable `function`
    // that held `DELETE FROM t` emptied the table.
    for (what, sql) in [
        (
            "a variable named function",
            with_vars("function text := 'x';", "EXECUTE function;"),
        ),
        (
            "a variable named procedure",
            with_vars("procedure text := 'x';", "EXECUTE procedure;"),
        ),
        (
            "with INTO",
            with_vars("function text := 'x'; n int;", "EXECUTE function INTO n;"),
        ),
        (
            "with USING",
            with_vars("function text := 'x';", "EXECUTE function USING 1, 2;"),
        ),
        (
            "in a RETURN QUERY",
            with_vars("function text := 'x';", "RETURN QUERY EXECUTE function;"),
        ),
        (
            "as the query of a FOR loop",
            with_vars(
                "function text := 'x'; r record;",
                "FOR r IN EXECUTE function LOOP NULL; END LOOP;",
            ),
        ),
        (
            "as the query of an OPEN",
            with_vars(
                "procedure text := 'x'; c refcursor;",
                "OPEN c FOR EXECUTE procedure;",
            ),
        ),
        (
            "after THEN",
            with_vars(
                "function text := 'x';",
                "IF true THEN EXECUTE function; END IF;",
            ),
        ),
        (
            "in an exception handler",
            with_vars(
                "function text := 'x';",
                "PERFORM 1; EXCEPTION WHEN others THEN EXECUTE function;",
            ),
        ),
        (
            "after a CREATE TRIGGER of its own",
            function(
                "CREATE TRIGGER t AFTER INSERT ON {schema}.x FOR EACH ROW EXECUTE FUNCTION {schema}.g(); EXECUTE function;",
            ),
        ),
    ] {
        refused_with(what, &sql, &["dynamic-sql"]);
    }
}

#[test]
fn execute_function_is_refused_at_the_top_of_a_step_and_inside_a_function_made_in_a_body() {
    for (what, sql) in [
        (
            "a top-level EXECUTE function",
            "EXECUTE function;".to_string(),
        ),
        (
            "a top-level EXECUTE procedure",
            "EXECUTE procedure;".to_string(),
        ),
        (
            "in upper case",
            with_vars("function text := 'x';", "EXECUTE FUNCTION;"),
        ),
        (
            "in a DO block",
            "DO $$ DECLARE function text := 'x'; BEGIN EXECUTE function; END $$;".to_string(),
        ),
        (
            "in a function that a body makes",
            function(
                "CREATE FUNCTION {schema}.g() RETURNS void LANGUAGE plpgsql SET search_path = {schema}, pg_temp AS $b$ DECLARE function text := 'x'; BEGIN EXECUTE function; END $b$;",
            ),
        ),
        (
            "in a CREATE TRIGGER whose EXECUTE is not followed by a function and a bracket",
            "CREATE TRIGGER t AFTER INSERT ON {schema}.x FOR EACH ROW EXECUTE FUNCTION;"
                .to_string(),
        ),
    ] {
        refused_with(what, &sql, &["dynamic-sql"]);
    }
}

#[test]
fn a_trigger_that_executes_a_function_still_passes_at_the_top_of_a_step_and_in_a_body() {
    for (what, sql) in [
        (
            "EXECUTE FUNCTION",
            "CREATE TRIGGER t AFTER INSERT ON {schema}.x FOR EACH ROW EXECUTE FUNCTION {schema}.g();"
                .to_string(),
        ),
        (
            "EXECUTE PROCEDURE",
            "CREATE TRIGGER t AFTER INSERT ON {schema}.x FOR EACH ROW EXECUTE PROCEDURE {schema}.g();"
                .to_string(),
        ),
        (
            "with a WHEN clause and arguments",
            "CREATE OR REPLACE TRIGGER t AFTER UPDATE ON {schema}.x FOR EACH ROW WHEN (old.a IS DISTINCT FROM new.a) EXECUTE FUNCTION {schema}.g('a', 'b');"
                .to_string(),
        ),
        (
            "a constraint trigger, in a body (the cost table has no row for it at the top of a step)",
            function(
                "CREATE CONSTRAINT TRIGGER t AFTER INSERT ON {schema}.x DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION {schema}.g();",
            ),
        ),
        (
            "with no FOR EACH clause",
            "CREATE TRIGGER t BEFORE TRUNCATE ON {schema}.x EXECUTE FUNCTION {schema}.g();"
                .to_string(),
        ),
        (
            "a function named function",
            "CREATE TRIGGER t AFTER INSERT ON {schema}.x FOR EACH ROW EXECUTE FUNCTION {schema}.function();"
                .to_string(),
        ),
        (
            "in a function body that makes a trigger",
            function(
                "CREATE TRIGGER t AFTER INSERT ON {schema}.x FOR EACH ROW EXECUTE FUNCTION {schema}.g();",
            ),
        ),
    ] {
        passes(what, &sql);
    }
}

#[test]
fn a_variable_with_the_name_of_a_word_the_lint_reads_is_not_a_way_past_it() {
    // The table of names the lint gives a meaning to in some place (the words that it lets pass
    // after EXECUTE, the call it trusts, the qualifiers it does not count as schemas, the
    // settings it allows). A variable with each of these names runs its text through EXECUTE
    // all the same, and it is refused.
    for name in [
        "function",
        "procedure",
        "format",
        "set_config",
        "pg_temp",
        "pg_context",
        "new",
        "old",
        "excluded",
        "local",
        "session",
        "atomic",
        "true",
        "nothing",
        "instead",
        "returns",
        "trigger",
    ] {
        let a = with_vars(&format!("{name} text := 'x';"), &format!("EXECUTE {name};"));
        refused_with(&format!("EXECUTE {name}"), &a, &["dynamic-sql"]);
        let b = with_vars(
            &format!("{name} text := 'x';"),
            &format!("EXECUTE {name} USING 1;"),
        );
        refused_with(&format!("EXECUTE {name} USING"), &b, &["dynamic-sql"]);
        let c = with_vars(
            &format!("{name} text := 'x';"),
            &format!("EXECUTE format({name}, 'a');"),
        );
        refused_with(&format!("EXECUTE format({name})"), &c, &["dynamic-sql"]);
    }
}

// ---- batch 2: a function with the name of a function the lint trusts ---------------------------

#[test]
fn a_function_named_format_or_set_config_is_refused_wherever_it_is_made() {
    // Measured on postgres:18: `{schema}.format(text, text)` that returns its second argument is
    // called by `format('%I', 'DELETE FROM t')` instead of the server's variadic format, and the
    // text it returns runs in EXECUTE. The lint trusts `EXECUTE format('literal', ...)`, so a
    // function of that name may not exist.
    let f = "(a text, b text) RETURNS text LANGUAGE sql SET search_path = {schema}, pg_temp AS $$ SELECT b $$;";
    for (what, sql, rule) in [
        (
            "qualified",
            format!("CREATE FUNCTION {{schema}}.format{f}"),
            "dynamic-sql",
        ),
        (
            "not qualified",
            format!("CREATE FUNCTION format{f}"),
            "dynamic-sql",
        ),
        (
            "quoted",
            format!("CREATE FUNCTION {{schema}}.\"format\"{f}"),
            "dynamic-sql",
        ),
        (
            "or replace",
            format!("CREATE OR REPLACE FUNCTION {{schema}}.format{f}"),
            "dynamic-sql",
        ),
        (
            "a procedure",
            "CREATE PROCEDURE {schema}.format() LANGUAGE sql SET search_path = {schema}, pg_temp AS $$ SELECT 1 $$;"
                .to_string(),
            "dynamic-sql",
        ),
        (
            "set_config",
            "CREATE FUNCTION {schema}.set_config(a text, b int, c boolean) RETURNS text LANGUAGE sql SET search_path = {schema}, pg_temp AS $$ SELECT b::text $$;"
                .to_string(),
            "setting",
        ),
        (
            "made inside a function body",
            function(
                "CREATE FUNCTION {schema}.format(a text, b text) RETURNS text LANGUAGE sql SET search_path = {schema}, pg_temp AS $b$ SELECT b $b$;",
            ),
            "dynamic-sql",
        ),
        (
            "made by an EXECUTE format whose template names it",
            function("EXECUTE format('CREATE FUNCTION {schema}.%I() RETURNS int LANGUAGE sql AS $q$ SELECT 1 $q$', 'format');"),
            "dynamic-sql",
        ),
    ] {
        refused_with(what, &sql, &[rule]);
    }
    // Names that only look like them, and a table of that name, pass.
    for (what, sql) in [
        (
            "a function named formatted",
            "CREATE FUNCTION {schema}.formatted() RETURNS text LANGUAGE sql SET search_path = {schema}, pg_temp AS $$ SELECT 'x' $$;",
        ),
        (
            "a table named format",
            "CREATE TABLE {schema}.format (id text PRIMARY KEY);",
        ),
    ] {
        passes(what, sql);
    }
}

// ---- batch 3: a carriage return alone is a line break (finding 2) ------------------------------

#[test]
fn a_comment_ends_at_a_carriage_return_alone_as_the_server_reads_it() {
    // Measured on postgres:18: `SELECT 1 -- c<CR>plus_cr AS x` is a syntax error at AS, so the
    // comment ended at the carriage return. The lint read the comment to the line feed, so a
    // statement after the carriage return was hidden inside the comment. The semicolon and the
    // GRANT below are seen now.
    refused_with(
        "a GRANT after a comment that ends at a carriage return",
        "INSERT INTO {schema}.t (a) VALUES (1) -- note\r; GRANT ALL ON {schema}.t TO PUBLIC; INSERT INTO {schema}.t (a)\n VALUES (2)",
        &["grant"],
    );
    refused_with(
        "a DROP of a rule",
        "INSERT INTO {schema}.t (a) VALUES (1) -- note\r; DROP RULE obop_own_no_insert ON {schema}.w; INSERT INTO {schema}.t (a)\n VALUES (2)",
        &["statement-kind"],
    );
    refused_with(
        "a write to the view, after a comment of a carriage return",
        "INSERT INTO {schema}.t (a) VALUES (1) -- note\r; DELETE FROM {schema}._own_alpha_item; INSERT INTO {schema}.t (a)\n VALUES (2)",
        &["import-write"],
    );
    // The same with a carriage return and a line feed, and with a line feed alone: the comment
    // ends at the first of them, as before.
    refused_with(
        "a line feed",
        "INSERT INTO {schema}.t (a) VALUES (1) -- note\n; GRANT ALL ON {schema}.t TO PUBLIC;",
        &["grant"],
    );
    refused_with(
        "a carriage return and a line feed",
        "INSERT INTO {schema}.t (a) VALUES (1) -- note\r\n; GRANT ALL ON {schema}.t TO PUBLIC;",
        &["grant"],
    );
    // A comment is still a comment: the words in it are not read.
    passes(
        "a comment with a carriage return after it",
        "INSERT INTO {schema}.t (a) VALUES (1) -- GRANT ALL ON {schema}.t TO PUBLIC;\r\nON CONFLICT DO NOTHING",
    );
    passes(
        "a comment to the end of the text",
        "INSERT INTO {schema}.t (a) VALUES (1) -- GRANT ALL\r",
    );
}

#[test]
fn two_string_constants_with_a_carriage_return_between_them_are_one_as_the_server_reads_them() {
    // Measured on postgres:18: `select 'a'<CR>'b'` is `ab`, and so are `'a'<CR><LF>'b'`,
    // `'a'<VT><LF>'b'` and a `--` comment line between them. The lint read two constants, so a
    // name written in pieces over two lines was not read as the name.
    for (what, sep) in [
        ("a carriage return", "\r"),
        ("a line feed", "\n"),
        ("a carriage return and a line feed", "\r\n"),
        ("a carriage return and blanks", "\r  \t"),
        ("a vertical tab before the line feed", "\u{b}\n"),
        ("a comment, a carriage return", " -- more\r"),
        ("a comment line after the break", "\r-- a whole line\r"),
        (
            "a comment line after the break, CRLF",
            "\r\n-- a whole line\r\n",
        ),
        ("two breaks", "\r\r"),
    ] {
        let sql = format!("INSERT INTO {{schema}}.t (a) VALUES ('_o'{sep}'wn_alpha_item')");
        refused_with(what, &sql, &["import-write"]);
    }
    // Two constants with no line break between them are not one (the server refuses the text),
    // and a block comment does not join them either.
    for (what, sep) in [
        ("a space", " "),
        ("a block comment and a line feed", " /* x */\n/* y */"),
    ] {
        let sql = format!("INSERT INTO {{schema}}.t (a) VALUES ('_o'{sep}'wn_alpha_item')");
        passes(what, &sql);
    }
}

#[test]
fn a_carriage_return_counts_as_a_line_break_in_the_line_numbers_and_in_the_strings() {
    // The line of a refusal: a carriage return, a line feed, and the two together are one break
    // each.
    let line_of = |sql: &str| -> usize {
        let r = lint_linked("alpha", &own(), sql, SqlKind::Sql).unwrap_err();
        r.iter().find(|p| p.rule == "grant").map_or(0, |p| p.line)
    };
    assert_eq!(
        line_of("INSERT INTO {schema}.t (a) VALUES (1);\nGRANT ALL ON {schema}.t TO PUBLIC;"),
        2
    );
    assert_eq!(
        line_of("INSERT INTO {schema}.t (a) VALUES (1);\rGRANT ALL ON {schema}.t TO PUBLIC;"),
        2
    );
    assert_eq!(
        line_of("INSERT INTO {schema}.t (a) VALUES (1);\r\nGRANT ALL ON {schema}.t TO PUBLIC;"),
        2
    );
    assert_eq!(
        line_of("INSERT INTO {schema}.t (a) VALUES (1);\r\r\nGRANT ALL ON {schema}.t TO PUBLIC;"),
        3
    );
    // A comment and a string over several lines count their breaks.
    assert_eq!(
        line_of(
            "/* a\rb\r\nc\nd */ INSERT INTO {schema}.t (a) VALUES ('x\ry');\nGRANT ALL ON {schema}.t TO PUBLIC;"
        ),
        6
    );
    // A function body with a carriage return in it: the line is counted from the line of the body.
    let r = lint_linked(
        "alpha",
        &own(),
        "CREATE FUNCTION {schema}.f() RETURNS void LANGUAGE plpgsql SET search_path = {schema}, pg_temp AS $$ BEGIN\r PERFORM 1;\r GRANT ALL ON {schema}.t TO PUBLIC; END $$;",
        SqlKind::Sql,
    )
    .unwrap_err();
    assert!(r.iter().any(|p| p.rule == "grant" && p.line == 3), "{r:?}");
}

#[test]
fn an_escape_string_reads_a_backslash_and_a_carriage_return_as_the_server_does() {
    // `E'..\<CR>..'` is a backslash that quotes a carriage return (the character itself), and the
    // string goes on. A backslash before a quote is a quote in an E string and is not in a plain one.
    refused_with(
        "a backslash and a carriage return inside an E string, then a name",
        "INSERT INTO {schema}.t (a) VALUES (E'x\\\r_own_alpha_item')",
        &["import-write"],
    );
    refused_with(
        "an E string over a carriage return, continued, with the name decoded",
        "INSERT INTO {schema}.t (a) VALUES (E'_o\\167n_alpha'\r'_item')",
        &["import-write"],
    );
    // A plain string ends at the quote after a backslash. What follows is code.
    refused_with(
        "a plain string that ends after a backslash",
        "INSERT INTO {schema}.t (a) VALUES ('x\\'); GRANT ALL ON {schema}.t TO PUBLIC; INSERT INTO {schema}.t (a) VALUES ('y')",
        &["grant"],
    );
}

// ---- batch 4: a name is every character outside ASCII (the same class as finding 2) --------------

#[test]
fn a_character_outside_ascii_is_a_letter_of_a_name_and_not_a_blank() {
    // Measured on postgres:18: `select 1 as a, <NBSP>E'x'` is a type named `<NBSP>e` and a string,
    // so the NBSP is a letter of a name, and what follows is a plain string with no escapes. The
    // lint read the NBSP as a blank and `E'x\'` as an escape string that goes on past the
    // backslash and the quote, so it read the text up to the next quote as one string and the
    // statements in it were hidden.
    refused_with(
        "an NBSP before E, a string that ends at the quote, then a GRANT",
        "INSERT INTO {schema}.t (a) VALUES (\u{a0}E'x\\'); GRANT ALL ON {schema}.t TO PUBLIC; INSERT INTO {schema}.t (a) VALUES ('y')",
        &["grant"],
    );
    refused_with(
        "the same with U& and a no-break space inside the prefix",
        "INSERT INTO {schema}.t (a) VALUES (\u{a0}U&'x\\'); GRANT ALL ON {schema}.t TO PUBLIC; INSERT INTO {schema}.t (a) VALUES ('y')",
        &["grant"],
    );
    refused_with(
        "GRANT, a no-break space and ALL are one word to the server: no known kind of statement",
        "GRANT\u{a0}ALL ON {schema}.t TO PUBLIC",
        &["statement-kind"],
    );
    // A statement that starts with a name that has a character outside ASCII in it is a statement
    // of no known kind (the server reads it as one word too).
    refused_with(
        "a byte order mark before the verb",
        "\u{feff}INSERT INTO {schema}.t (a) VALUES (1)",
        &["statement-kind"],
    );
    // A dollar-quote tag with characters outside ASCII is a tag: the body is one body.
    // (The cost table, `ddl::classify`, has its own scanner and does not know such a tag, so it
    // says `unpriced` and nothing else; read as top-level words the body would be refused for the
    // statement `PERFORM`, which is not a kind of statement a step may have.)
    let rules = found(
        "CREATE FUNCTION {schema}.f() RETURNS void LANGUAGE plpgsql SET search_path = {schema}, pg_temp AS $é€$ BEGIN PERFORM 1; END $é€$;",
    );
    assert!(
        rules.len() == 1 && rules[0].starts_with("[unpriced]"),
        "{rules:?}"
    );
    // A letter with an accent in a name passes as before.
    passes(
        "an accented name",
        "CREATE TABLE {schema}.tabell_över (id text PRIMARY KEY);",
    );
}

// ---- batch 5: the places a template of EXECUTE format puts a placeholder -------------------------

#[test]
fn a_placeholder_of_a_template_stands_where_a_name_or_a_value_stands_and_never_for_a_word() {
    // Measured on postgres:18 (round 3): `quote_ident` leaves a word that is not reserved as it is
    // (`drop`, `rule`, `alter`, `revoke`, `truncate`, `delete`), so `format('%I %I %I ON %I.%I',
    // 'drop', 'rule', 'r', 's', 'v')` is `drop rule r ON s.v`, and a function that runs it dropped
    // a rule. (GRANT, SELECT, FROM, ON and TO are reserved: quote_ident quotes them.) The record
    // said "never a keyword", and that did not hold. The lint now reads where the placeholders
    // stand.
    for (what, tpl) in [
        (
            "a statement made of placeholders",
            "EXECUTE format('%I %I %I ON %I.%I', 'drop', 'rule', 'r', 's', 'v');",
        ),
        (
            "a placeholder where a word of DROP stands",
            "EXECUTE format('DROP %I %I ON %I', 'rule', 'r', 'v');",
        ),
        (
            "a placeholder after a placeholder",
            "EXECUTE format('ALTER TABLE %I %I %I', 'x', 'disable', 'trigger');",
        ),
        (
            "a placeholder that makes the first word",
            "EXECUTE format('%I FROM x', 'select 1');",
        ),
        (
            "a function whose name is an argument",
            "EXECUTE format('SELECT %I(%L)', 'pg_sleep', '1');",
        ),
        (
            "a placeholder inside a string",
            "EXECUTE format('SELECT ''%I''', 'x');",
        ),
        (
            "a placeholder inside a comment",
            "EXECUTE format('SELECT 1 -- %I', 'x');",
        ),
        (
            "a placeholder inside a dollar-quoted text",
            "EXECUTE format('SELECT $q$%L$q$', 'x');",
        ),
        (
            "a function made with a name that is an argument",
            "EXECUTE format('CREATE FUNCTION {schema}.%I() RETURNS int LANGUAGE sql AS $q$ SELECT 1 $q$', 'format');",
        ),
        (
            "a numbered placeholder in a place of a word",
            "EXECUTE format('%1$I %2$I', 'drop', 'x');",
        ),
    ] {
        refused_with(what, &function(tpl), &["dynamic-sql"]);
    }
    // The forms that a real template has pass.
    for (what, tpl) in [
        (
            "an INSERT",
            "EXECUTE format('INSERT INTO {schema}.%I (id, name) VALUES (%L, %L)', 't', 'a', 'b');",
        ),
        (
            "a DELETE with a WHERE",
            "EXECUTE format('DELETE FROM {schema}.%I WHERE id = %L AND note = ''100%%''', 't', 'a');",
        ),
        (
            "an UPDATE",
            "EXECUTE format('UPDATE {schema}.%I SET %I = %L WHERE id = %L', 't', 'c', 'v', 'a');",
        ),
        (
            "a read into a variable",
            "EXECUTE format('SELECT count(*) FROM {schema}.%I', 't') INTO n;",
        ),
        (
            "a table and a constraint",
            "EXECUTE format('ALTER TABLE {schema}.%I ADD CONSTRAINT %I CHECK (at >= %L AND at < %L)', 't', 'c', 'a', 'b');",
        ),
        (
            "a table made like another",
            "EXECUTE format('CREATE TABLE IF NOT EXISTS {schema}.%I (LIKE {schema}.%I INCLUDING ALL)', 'a', 'b');",
        ),
        (
            "an index",
            "EXECUTE format('CREATE INDEX IF NOT EXISTS %I ON {schema}.%I (id)', 'i', 't');",
        ),
        (
            "a drop of a table",
            "EXECUTE format('DROP TABLE IF EXISTS {schema}.%I', 't');",
        ),
        (
            "numbered placeholders",
            "EXECUTE format('DELETE FROM {schema}.%1$I WHERE id = %2$L OR id = %2$L', 't', 'a');",
        ),
    ] {
        let sql = with_vars("n int;", tpl);
        passes(what, &sql);
    }
}

// ---- batch 6: a step text that the server would not read as the lint does --------------------------

#[test]
fn a_zero_character_in_a_step_is_refused() {
    // PostgreSQL's wire protocol ends a query at a zero byte, and the client library refuses a
    // text with one in it. The lint says so early, with a rule, and says where.
    refused_with(
        "a zero character after the statement",
        "INSERT INTO {schema}.t (a) VALUES (1)\0; GRANT ALL ON {schema}.t TO PUBLIC;",
        &["syntax"],
    );
    refused_with(
        "a zero character in a string",
        "INSERT INTO {schema}.t (a) VALUES ('a\0b')",
        &["syntax"],
    );
}

#[test]
fn what_a_step_file_can_hold_is_text_that_is_valid_utf8() {
    // A step is `&'static str`, written with `include_str!`, which does not compile a file that is
    // not UTF-8, and `ModuleMigration::sql` takes a `&str`. So a step text that is not UTF-8 has no
    // way in, and there is nothing for the lint to read (`from_utf8` of such bytes is an error).
    assert!(String::from_utf8(vec![b'I', b'N', 0xff, 0xfe]).is_err());
    // What is valid UTF-8 and unusual is read as the server reads it: a byte order mark is a
    // letter of a name (batch 4), and a character of any plane is a letter of a name too.
    refused_with(
        "a character of a plane above the first, before the verb",
        "\u{1F600}INSERT INTO {schema}.t (a) VALUES (1)",
        &["statement-kind"],
    );
}

// ---- batch 7: the escape forms of the last review, in a body and in a string of a body ---------

#[test]
fn every_escape_form_that_writes_the_name_of_the_view_in_a_body_is_read() {
    // `_own_alpha_item` written with each form the server accepts, in a string of a dollar-quoted
    // body that is handed to a DELETE through a variable, and as a name of a statement.
    for (form, lit) in [
        ("an octal escape", r"E'\137own_alpha_item'"),
        ("a hex escape", r"E'\x5fown_alpha_item'"),
        ("a four-digit unicode escape", r"E'\u005fown_alpha_item'"),
        (
            "an eight-digit unicode escape",
            r"E'\U0000005fown_alpha_item'",
        ),
        ("U& with the default escape", r"U&'\005fown_alpha_item'"),
        ("U& with the six-digit form", r"U&'\+00005fown_alpha_item'"),
        (
            "U& and a doubled backslash that is not an escape",
            r"U&'\\005fown_alpha_item'",
        ),
        ("a name with a doubled quote", "E'_own_alpha_item'''"),
    ] {
        let sql = function(&format!("PERFORM {lit};"));
        // A doubled backslash makes `\005f` text, not an underscore: the name is not written and
        // the string does not name the view.
        if form.contains("not an escape") {
            passes(form, &sql);
        } else {
            refused_with(form, &sql, &["import-write"]);
        }
    }
    // UESCAPE names another escape character, which the lint does not follow: refused whole.
    refused_with(
        "U& with UESCAPE",
        &function(r"PERFORM U&'!005fown_alpha_item' UESCAPE '!';"),
        &["outside-schema"],
    );
    refused_with(
        "a name in U&\"...\" with UESCAPE",
        "INSERT INTO {schema}.t SELECT 1 FROM U&\"!005fown_alpha_item\" UESCAPE '!'",
        &["outside-schema"],
    );
}

#[test]
fn a_function_body_in_an_escape_form_is_refused_with_standard_conforming_strings_on_or_off() {
    // On (the default): the backslash is a character in a plain string and an escape in E'...'.
    // Off: it would be an escape in a plain string too. The lint refuses the body with a backslash
    // in either way (`escape-body`) and refuses the setting that turns it off.
    for (what, lit) in [
        (
            "a plain body with an octal escape",
            r"'BEGIN PERFORM 1; END -- \137'",
        ),
        ("an E body", r"E'BEGIN PERFORM 1; END'"),
        ("a U& body", r"U&'BEGIN PERFORM 1; END'"),
    ] {
        let sql = format!("{HEADER} AS {lit};");
        refused_with(what, &sql, &["escape-body"]);
    }
    for what in [
        "SET LOCAL standard_conforming_strings = off;",
        "PERFORM set_config('standard_conforming_strings', 'off', true);",
        "SET standard_conforming_strings TO off;",
    ] {
        refused_with(what, &function(what), &[]);
    }
}

#[test]
fn a_function_that_drops_or_changes_a_rule_or_the_view_is_refused_in_every_form_a_body_can_hold() {
    // The guard on the view is three rules and a missing right. A statement of a function body
    // that drops or changes them, or the view, is refused by the kind of statement or by the name.
    for (what, stmt, rule) in [
        (
            "DROP RULE",
            "DROP RULE obop_own_no_insert ON {schema}._own_alpha_item;",
            "role-change",
        ),
        (
            "DROP RULE on a view over the view",
            "DROP RULE obop_own_no_insert ON {schema}.w;",
            "role-change",
        ),
        (
            "ALTER TABLE .. DISABLE RULE on the view",
            "ALTER TABLE {schema}._own_alpha_item DISABLE RULE obop_own_no_insert;",
            "import-write",
        ),
        (
            "ALTER VIEW",
            "ALTER VIEW {schema}._own_alpha_item SET (security_invoker = false);",
            "role-change",
        ),
        (
            "CREATE RULE",
            "CREATE RULE r AS ON INSERT TO {schema}.w DO INSTEAD NOTHING;",
            "role-change",
        ),
        (
            "DROP VIEW",
            "DROP VIEW {schema}._own_alpha_item;",
            "import-write",
        ),
        (
            "CREATE OR REPLACE VIEW",
            "CREATE OR REPLACE VIEW {schema}._own_alpha_item AS SELECT 1 AS id;",
            "import-write",
        ),
        (
            "DROP TRIGGER on the view",
            "DROP TRIGGER t ON {schema}._own_alpha_item;",
            "import-write",
        ),
        (
            "a rule dropped by a statement built with placeholders",
            "EXECUTE format('DROP RULE %I ON %I', 'obop_own_no_insert', '_own_alpha_item');",
            "dynamic-sql",
        ),
    ] {
        refused_with(what, &function(stmt), &[rule]);
    }
    // And the same as a statement of a step.
    refused_with(
        "DROP RULE as a step",
        "DROP RULE obop_own_no_insert ON {schema}.w;",
        &["statement-kind"],
    );
}

#[test]
fn a_function_that_calls_a_function_or_a_procedure_is_read_in_each_body() {
    // A write is read where it is written: in the function that holds it, not at the call.
    let g = "CREATE FUNCTION {schema}.g() RETURNS void LANGUAGE plpgsql SET search_path = {schema}, pg_temp AS $a$ BEGIN DELETE FROM _own_alpha_item; END $a$;";
    refused_with("the callee writes the view", g, &["import-write"]);
    let p = "CREATE PROCEDURE {schema}.p() LANGUAGE plpgsql SET search_path = {schema}, pg_temp AS $a$ BEGIN DELETE FROM _own_alpha_item; END $a$;";
    refused_with("the procedure writes the view", p, &["import-write"]);
    // A caller that holds nothing but a call is passed, as is a CALL in a body: the callee is
    // another statement of the step and is read there.
    passes(
        "a function that performs another function",
        &function("PERFORM {schema}.g();"),
    );
    passes(
        "a function that calls a procedure",
        &function("CALL {schema}.p();"),
    );
    // A top-level CALL is not a kind of statement a step may have.
    refused_with(
        "a CALL as a step",
        "CALL {schema}.p();",
        &["statement-kind"],
    );
}

// ---- batch 8: names and keywords built in an argument, each marked as the record marks it ----------

#[test]
fn a_keyword_built_in_an_argument_is_refused_by_the_lint_and_a_name_built_there_passes_it() {
    // Refused by the lint: the words of the statement are not placeholders.
    for (what, tpl) in [
        (
            "a verb built with chr() and a concatenation",
            "EXECUTE format('%I %I', chr(100) || 'rop', 'table');",
        ),
        (
            "a whole statement decoded from hex text",
            "EXECUTE format('%I', convert_from(decode('64726f70207461626c65', 'hex'), 'utf8'));",
        ),
        (
            "words of the statement after a placeholder",
            "EXECUTE format('ALTER TABLE {schema}.t %I %I', 'disable', 'trigger');",
        ),
        (
            "a template that is itself built by format",
            "EXECUTE format(format('%s', 'DELETE FROM x'));",
        ),
        (
            "a template that is a concatenation",
            "EXECUTE format('DELETE FROM ' || 'x');",
        ),
        (
            "a bare concatenation",
            "EXECUTE 'DELETE FROM ' || quote_ident(chr(120));",
        ),
    ] {
        refused_with(what, &function(tpl), &["dynamic-sql"]);
    }
    // Passed by the lint: a name or a value built in an argument, where a name or a value stands.
    // The lint reads words and not values. A name of the view is stopped by the database (right and
    // rules: `modread_tests`), and the typed table's own name, built, is the owner role's own doing
    // that Decision 11 accepts (`the_owner_role_can_still_write_the_typed_table_by_an_alias_...`, in `modread_tests`).
    for (what, tpl) in [
        (
            "a name built with chr()",
            "EXECUTE format('DELETE FROM {schema}.%I', chr(116) || 'ag');",
        ),
        (
            "a name decoded from hex text",
            "EXECUTE format('DELETE FROM {schema}.%I', convert_from(decode('746167', 'hex'), 'utf8'));",
        ),
        (
            "a name built by a concatenation",
            "EXECUTE format('DELETE FROM {schema}.%I', 'ta' || 'g');",
        ),
        (
            "a name built by format inside format",
            "EXECUTE format('DELETE FROM {schema}.%I', format('%s%s', 'ta', 'g'));",
        ),
        (
            "a value built in an argument",
            "EXECUTE format('DELETE FROM {schema}.t WHERE id = %L', chr(120));",
        ),
    ] {
        passes(what, &function(tpl));
    }
}

// ---- batch 9: a table qualified by a placeholder, and a qualified name in a list --------------------

#[test]
fn a_table_qualified_by_a_placeholder_or_listed_after_truncate_or_drop_is_a_relation_of_that_schema()
 {
    // `format('DELETE FROM %I.%I', 'public', 'x')` is not a way to name the typed table: the first
    // placeholder stands for a schema, and a schema other than the module's own is refused where a
    // relation is meant. (Round 3 measured that the record's old example of the owner role's
    // reach, this one, was refused by the lint; the way that gets through is in `modread_tests`.)
    for (what, tpl) in [
        ("DELETE", "EXECUTE format('DELETE FROM %I.%I', 'a', 'b');"),
        (
            "INSERT",
            "EXECUTE format('INSERT INTO %I.%I (id) VALUES (%L)', 'a', 'b', 'c');",
        ),
        (
            "UPDATE",
            "EXECUTE format('UPDATE %I.%I SET a = 1', 'a', 'b');",
        ),
        (
            "TRUNCATE in a list",
            "EXECUTE format('TRUNCATE {schema}.t, %I.%I', 'a', 'b');",
        ),
        (
            "DROP TABLE in a list",
            "EXECUTE format('DROP TABLE IF EXISTS {schema}.t, %I.%I', 'a', 'b');",
        ),
    ] {
        refused_with(what, &function(tpl), &["outside-schema"]);
    }
    // Written out, a schema that is not the module's own in a list is refused too.
    refused_with(
        "TRUNCATE in a list of a body",
        &function("TRUNCATE {schema}.t, other.u;"),
        &["outside-schema"],
    );
    refused_with(
        "DROP TABLE in a list",
        "DROP TABLE {schema}.t, other.u;",
        &["outside-schema"],
    );
    // A list of the module's own relations passes.
    passes(
        "TRUNCATE in a list of the module's own tables",
        &function("TRUNCATE {schema}.t, {schema}.u;"),
    );
    passes(
        "DROP TABLE in a list of the module's own tables",
        "DROP TABLE IF EXISTS {schema}.t, {schema}.u;",
    );
}
