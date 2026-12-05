//! D99 Decision 18, the fourth fix round: the template of an `EXECUTE format` is read as the
//! server will get it, and a few smaller rules of the lint.
//!
//! The independent review of the third round found three ways to write the typed table of the
//! store as the owner role that the lint passed (`DELETE FROM %1$I.%2$I`, a template that leaves a
//! comment open for an argument to close, and a function made inside a template, whose body was
//! never read). Each is a batch here, with plain synthetic names (`alpha_item`, `t`, `x`), and the
//! server-level test that shows what the text does is `modread_tests`, in this crate. Then the
//! smaller findings: `SET SCHEMA` in a body, a parameter named `language`, more words that are
//! followed by a relation, a CTE named `update`, and the guards that no test depended on.
//!
//! No server is needed here.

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

// ---- batch 1: a placeholder that stands for a schema, numbered or not -----------------------------

#[test]
fn a_numbered_placeholder_before_a_dot_is_refused_as_the_plain_one_is() {
    // `format('DELETE FROM %1$I.%2$I', 'public', 'alpha_item')` emptied the typed table (measured,
    // round 4): the lint replaced the text `%I` and left `%1$I` as it was, so no qualifier was seen.
    for (what, tpl) in [
        (
            "DELETE, numbered",
            "EXECUTE format('DELETE FROM %1$I.%2$I', 'public', 'alpha_item');",
        ),
        (
            "DELETE, numbered in the other order",
            "EXECUTE format('DELETE FROM %2$I.%1$I', 'alpha_item', 'public');",
        ),
        (
            "INSERT, numbered",
            "EXECUTE format('INSERT INTO %1$I.%2$I SELECT 1', 'public', 'alpha_item');",
        ),
        (
            "USING, numbered",
            "EXECUTE format('DELETE FROM {schema}.t USING %1$I.%2$I AS a', 'public', 'alpha_item');",
        ),
        (
            "TRUNCATE, numbered",
            "EXECUTE format('TRUNCATE %1$I.%2$I', 'public', 'alpha_item');",
        ),
        (
            "a literal placeholder before a dot",
            "EXECUTE format('SELECT %1$L.x', 'public');",
        ),
        (
            "a column qualified by a placeholder",
            "EXECUTE format('SELECT %I.id FROM {schema}.t AS %I', 'a', 'a');",
        ),
    ] {
        refused_with(what, &function(tpl), &["outside-schema"]);
    }
}

#[test]
fn a_placeholder_qualifier_is_refused_even_when_the_template_defines_the_name_used_for_it() {
    // The name rules read the template with a name where a placeholder stands. A template that
    // defines that name as an alias (`... {schema}.t x`) would have the qualifier read as the
    // alias: the placeholder is refused where it stands before a dot, whatever else is in the text.
    for (what, tpl) in [
        (
            "an alias called x",
            "EXECUTE format('DELETE FROM %I.%I USING {schema}.t x WHERE x.id = 1', 'public', 'alpha_item');",
        ),
        (
            "an alias called x, numbered",
            "EXECUTE format('DELETE FROM %1$I.%2$I USING {schema}.t AS x', 'public', 'alpha_item');",
        ),
    ] {
        refused_with(what, &function(tpl), &["outside-schema"]);
    }
}

#[test]
fn a_name_after_a_dot_is_still_a_placeholder_that_passes_and_a_schema_written_out_is_read() {
    for (what, tpl) in [
        (
            "the schema written out, numbered",
            "EXECUTE format('DELETE FROM {schema}.%1$I WHERE id = %2$L', 't', 'a');",
        ),
        (
            "the schema written out, plain",
            "EXECUTE format('DELETE FROM {schema}.%I', 't');",
        ),
    ] {
        passes(what, &function(tpl));
    }
    for (what, tpl) in [
        (
            "a literal schema before a built name",
            "EXECUTE format('DELETE FROM public.%I', 'alpha_item');",
        ),
        (
            "another schema before a numbered name",
            "EXECUTE format('DELETE FROM other.%1$I', 'alpha_item');",
        ),
    ] {
        refused_with(what, &function(tpl), &["outside-schema"]);
    }
}

#[test]
fn a_placeholder_that_touches_a_word_makes_one_name_of_both_and_is_read_as_one() {
    // `format('DELETE FROM %1$Iublic.alpha_item', 'p')` is `DELETE FROM public.alpha_item`: the
    // argument and the letters after the placeholder are one name to the server. The name rules
    // read the template with a name where the placeholder stands, so the two are one word there
    // too. (Read as two tokens, the qualifier `ublic` was no schema the lint knew.)
    for (what, tpl) in [
        (
            "plain, a schema made of an argument and a word",
            "EXECUTE format('DELETE FROM %Iublic.alpha_item', 'p');",
        ),
        (
            "numbered, a schema made of an argument and a word",
            "EXECUTE format('DELETE FROM %1$Iublic.alpha_item', 'p');",
        ),
        (
            "numbered, a table made of an argument and a word",
            "EXECUTE format('DELETE FROM other.%1$Ilpha_item', 'a');",
        ),
    ] {
        refused_with(what, &function(tpl), &["outside-schema"]);
    }
}

// ---- batch 2: a template that does not tokenize ----------------------------------------------------

#[test]
fn a_template_that_leaves_a_comment_a_string_or_a_name_open_is_refused() {
    // An argument closes what the template leaves open, and the text after it is the argument's
    // own: `format('DELETE FROM {schema}.t WHERE /* %L', 'x */ true; DELETE FROM other.t -- ')` is
    // two statements, and the lint read none of the template (measured, round 4).
    for (what, tpl) in [
        (
            "an open block comment",
            "EXECUTE format('DELETE FROM {schema}.t WHERE /* %L', 'x */ true; DELETE FROM other.t -- ');",
        ),
        (
            "an open string",
            "EXECUTE format('SELECT ''%I', 'x'' ; GRANT SELECT ON {schema}.t TO PUBLIC ; --');",
        ),
        (
            "an open dollar-quoted text",
            "EXECUTE format('SELECT $q$ %L', 'x');",
        ),
        ("an open quoted name", "EXECUTE format('SELECT \"%I', 'x');"),
        (
            "an open escape string",
            "EXECUTE format('SELECT E''%L', 'x');",
        ),
        (
            "an open comment and no placeholder",
            "EXECUTE format('DELETE FROM {schema}.t /*');",
        ),
        (
            "an open string and no placeholder",
            "EXECUTE format('SELECT ''x');",
        ),
    ] {
        refused_with(what, &function(tpl), &["dynamic-sql"]);
    }
    // A template that closes what it opens passes.
    passes(
        "a closed comment and a closed string",
        &function(
            "EXECUTE format('DELETE FROM {schema}.t /* old */ WHERE id = %L AND note = ''x''', 'a');",
        ),
    );
}

// ---- batch 3: a function made by a template --------------------------------------------------------

#[test]
fn a_function_or_a_procedure_made_by_a_template_is_refused_because_its_body_is_not_read() {
    // `format('CREATE FUNCTION {schema}.g() ... AS $y$ DELETE FROM public.alpha_item $y$')` made a
    // function whose body no rule had read, and a call of it emptied the typed table (measured,
    // round 4).
    for (what, tpl) in [
        (
            "a body in a dollar-quoted text",
            "EXECUTE format('CREATE FUNCTION {schema}.g() RETURNS void LANGUAGE sql SET search_path = {schema}, pg_temp AS $y$ DELETE FROM public.alpha_item $y$');",
        ),
        (
            "a body in a string",
            "EXECUTE format('CREATE FUNCTION {schema}.g() RETURNS void LANGUAGE sql SET search_path = {schema}, pg_temp AS ''DELETE FROM public.alpha_item''');",
        ),
        (
            "a procedure",
            "EXECUTE format('CREATE PROCEDURE {schema}.p() LANGUAGE sql SET search_path = {schema}, pg_temp AS $y$ DELETE FROM public.alpha_item $y$');",
        ),
        (
            "OR REPLACE",
            "EXECUTE format('CREATE OR REPLACE FUNCTION {schema}.g() RETURNS void LANGUAGE sql SET search_path = {schema}, pg_temp AS $y$ SELECT 1 $y$');",
        ),
        (
            "a function with a built name",
            "EXECUTE format('CREATE FUNCTION {schema}.%I() RETURNS void LANGUAGE sql SET search_path = {schema}, pg_temp AS $y$ SELECT 1 $y$', 'g');",
        ),
        (
            "a function after another statement",
            "EXECUTE format('SELECT 1; CREATE FUNCTION {schema}.g() RETURNS void LANGUAGE sql SET search_path = {schema}, pg_temp AS $y$ SELECT 1 $y$');",
        ),
    ] {
        refused_with(what, &function(tpl), &["dynamic-sql"]);
    }
    // A DO block in a template is refused as a DO block of a body is.
    refused_with(
        "a DO block in a template",
        &function("EXECUTE format('DO $y$ BEGIN DELETE FROM public.alpha_item; END $y$');"),
        &["statement-kind"],
    );
    // The same function written in the step is read where it is written: a write to the typed
    // table by its name is refused there.
    refused_with(
        "the same function written in the step",
        "CREATE FUNCTION {schema}.g() RETURNS void LANGUAGE sql SET search_path = {schema}, pg_temp AS $y$ DELETE FROM public.alpha_item $y$;",
        &["outside-schema"],
    );
    // A trigger made by a template names a function and holds no body: it passes.
    passes(
        "a trigger made by a template",
        &function(
            "EXECUTE format('CREATE TRIGGER %I AFTER INSERT ON {schema}.t FOR EACH ROW EXECUTE FUNCTION {schema}.f()', 'tg');",
        ),
    );
}

// ---- batch 4: SET SCHEMA, the language clause, more relation words, a CTE named update -------------

#[test]
fn set_schema_is_refused_in_a_function_body_and_in_a_template_as_at_the_top_of_a_step() {
    for (what, sql) in [
        (
            "at the top of a step",
            "ALTER TABLE {schema}.t SET SCHEMA public;".to_string(),
        ),
        (
            "in a function body",
            function("ALTER TABLE {schema}.t SET SCHEMA public;"),
        ),
        (
            "in a function body, after another statement",
            function("PERFORM 1; ALTER TABLE {schema}.t SET SCHEMA other;"),
        ),
    ] {
        refused_with(what, &sql, &["outside-schema"]);
    }
    // The words built: quote_ident leaves `schema` as it is, so `SET %I public` is `SET SCHEMA
    // public`. A placeholder after SET is a column in an UPDATE only.
    refused_with(
        "SET %I in an ALTER",
        &function("EXECUTE format('ALTER TABLE {schema}.t SET %I public', 'schema');"),
        &["dynamic-sql"],
    );
    refused_with(
        "SET %I in an ALTER, numbered",
        &function("EXECUTE format('ALTER TABLE {schema}.t SET %1$I public', 'schema');"),
        &["dynamic-sql"],
    );
    passes(
        "SET %I in an UPDATE",
        &function("EXECUTE format('UPDATE {schema}.t SET %I = %L WHERE id = %L', 'a', 'v', 'k');"),
    );
    passes(
        "a column named schema in an UPDATE of a body",
        &function("UPDATE {schema}.t SET schema = 'x' WHERE id = 1;"),
    );
}

#[test]
fn a_function_has_one_language_clause_and_a_parameter_named_language_is_refused() {
    // `g(language sql)` has the word `language` followed by `sql` before the real clause: the
    // first `language` word was read as the clause (measured, round 4, lint only).
    refused_with(
        "a parameter named language",
        "CREATE FUNCTION {schema}.g(language sql) RETURNS int LANGUAGE plperl SET search_path = {schema}, pg_temp AS $$ return 1; $$;",
        &["language"],
    );
    refused_with(
        "two clauses",
        "CREATE FUNCTION {schema}.g() RETURNS int LANGUAGE sql LANGUAGE plpgsql SET search_path = {schema}, pg_temp AS $$ SELECT 1 $$;",
        &["language"],
    );
    passes(
        "one clause",
        "CREATE FUNCTION {schema}.g() RETURNS int LANGUAGE sql SET search_path = {schema}, pg_temp AS $$ SELECT 1 $$;",
    );
}

#[test]
fn a_relation_after_using_call_inherit_concurrently_or_column_is_of_the_modules_schema() {
    for (what, body) in [
        (
            "MERGE ... USING",
            "MERGE INTO {schema}.t AS d USING tenant.alpha_item s ON d.id = s.id WHEN NOT MATCHED THEN INSERT (id) VALUES (s.id);",
        ),
        (
            "DELETE ... USING",
            "DELETE FROM {schema}.t USING tenant.alpha_item a WHERE a.id = t.id;",
        ),
        ("CALL", "CALL tenant.p();"),
        ("INHERIT", "ALTER TABLE {schema}.t INHERIT tenant.parent;"),
        (
            "REFRESH ... CONCURRENTLY",
            "REFRESH MATERIALIZED VIEW CONCURRENTLY tenant.mv;",
        ),
        ("COMMENT ON COLUMN", "COMMENT ON COLUMN tenant.t.c IS 'x';"),
    ] {
        refused_with(what, &function(body), &["outside-schema"]);
    }
    for (what, body) in [
        (
            "MERGE ... USING of the module's own table",
            "MERGE INTO {schema}.t AS d USING {schema}.u s ON d.id = s.id WHEN NOT MATCHED THEN INSERT (id) VALUES (s.id);",
        ),
        ("CALL of its own procedure", "CALL {schema}.p();"),
        (
            "COMMENT ON COLUMN of its own table",
            "COMMENT ON COLUMN {schema}.t.c IS 'x';",
        ),
    ] {
        passes(what, &function(body));
    }
}

#[test]
fn a_cte_named_update_or_delete_does_not_make_a_query_a_change() {
    // `update` is a name the language lets a table or a CTE have. The statement is a SELECT, and
    // the step is refused as a query is, and a SELECT INTO that makes a table is not hidden.
    for (what, sql) in [
        (
            "WITH update AS",
            "WITH update AS (SELECT 1 AS a FROM {schema}.t) SELECT a INTO {schema}.n FROM update;",
        ),
        (
            "WITH RECURSIVE delete(a) AS",
            "WITH RECURSIVE delete(a) AS (SELECT 1) SELECT a INTO {schema}.n FROM delete;",
        ),
        (
            "a second CTE named update",
            "WITH a AS (SELECT 1 AS x FROM {schema}.t), update AS (SELECT x FROM a) SELECT x INTO {schema}.n FROM update;",
        ),
    ] {
        refused_with(what, sql, &["statement-kind"]);
    }
    // A change that has a CTE named like a verb is still a change.
    passes(
        "a CTE named update in front of an UPDATE",
        "WITH update AS (SELECT 1 AS a) UPDATE {schema}.t SET a = 1 WHERE id IN (SELECT a FROM update);",
    );
    let ok = lint_linked(
        "alpha",
        &own(),
        "WITH update AS (SELECT 1 AS a) UPDATE {schema}.t SET a = 1 WHERE id IN (SELECT a FROM update);",
        SqlKind::Sql,
    )
    .unwrap();
    assert!(ok[0].writes_rows, "an UPDATE after a CTE writes rows");
}

// ---- batch 5: the guards that no test depended on --------------------------------------------------

#[test]
fn a_statement_of_a_template_starts_with_a_word_the_lint_knows_and_the_usual_ones_pass() {
    // The verb rule: a template with a placeholder starts with SELECT, INSERT, UPDATE, DELETE,
    // WITH, CREATE, ALTER, DROP, TRUNCATE, COMMENT, REFRESH, ANALYZE or REINDEX. These are refused
    // by it alone (every placeholder stands where a name or a value stands).
    for (what, tpl) in [
        (
            "MERGE",
            "EXECUTE format('MERGE INTO {schema}.t USING {schema}.u ON t.id = u.id WHEN MATCHED THEN UPDATE SET a = %L', 'x');",
        ),
        ("VALUES", "EXECUTE format('VALUES (%L)', 'x');"),
        ("TABLE", "EXECUTE format('TABLE {schema}.%I', 't');"),
        (
            "a statement after the first",
            "EXECUTE format('SELECT 1; VALUES (%L)', 'x');",
        ),
    ] {
        refused_with(what, &function(tpl), &["dynamic-sql"]);
    }
    for (what, tpl) in [
        ("TRUNCATE", "EXECUTE format('TRUNCATE {schema}.%I', 't');"),
        (
            "COMMENT",
            "EXECUTE format('COMMENT ON TABLE {schema}.%I IS %L', 't', 'x');",
        ),
        (
            "REFRESH",
            "EXECUTE format('REFRESH MATERIALIZED VIEW {schema}.%I', 'v');",
        ),
        ("ANALYZE", "EXECUTE format('ANALYZE {schema}.%I', 't');"),
        (
            "REINDEX",
            "EXECUTE format('REINDEX TABLE {schema}.%I', 't');",
        ),
    ] {
        passes(what, &function(tpl));
    }
}

#[test]
fn a_vertical_tab_after_the_line_break_between_two_constants_is_a_blank() {
    // `'a'<LF><VT>'b'` is one constant to the server (the vertical tab is a blank). The first loop
    // of the tokenizer reads blanks before the break and the second after it.
    for (what, sep) in [
        ("a line feed and a vertical tab", "\n\u{b}"),
        ("a carriage return and a vertical tab", "\r\u{b}"),
        ("a line feed, a vertical tab, a form feed", "\n\u{b}\u{c}"),
    ] {
        let sql = format!("INSERT INTO {{schema}}.t (a) VALUES ('_o'{sep}'wn_alpha_item')");
        refused_with(what, &sql, &["import-write"]);
    }
}

#[test]
fn a_trigger_clause_names_a_function_and_a_bracket_or_it_is_an_execute() {
    passes(
        "EXECUTE FUNCTION with its bracket",
        "CREATE TRIGGER t AFTER INSERT ON {schema}.t FOR EACH ROW EXECUTE FUNCTION {schema}.f();",
    );
    for (what, sql) in [
        (
            "no bracket after the name",
            "CREATE TRIGGER t AFTER INSERT ON {schema}.t FOR EACH ROW EXECUTE FUNCTION {schema}.f;",
        ),
        (
            "no name",
            "CREATE TRIGGER t AFTER INSERT ON {schema}.t FOR EACH ROW EXECUTE FUNCTION;",
        ),
    ] {
        refused_with(what, sql, &["dynamic-sql"]);
    }
}
