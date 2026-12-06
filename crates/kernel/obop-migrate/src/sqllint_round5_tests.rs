//! D99 Decision 18, the fifth fix round (the second round of the re-review of the fourth).
//!
//! The independent review of the fourth round found that `RESET search_path` and `RESET ALL` undo
//! the function's own `SET search_path` and let an unqualified name reach the typed table, that a
//! qualifier is read as a schema only after a list of words (so a name after a comma that follows
//! a `JOIN ... ON` condition, an `INHERITS (a.b)` or an `OWNED BY a.b.c` named a table in another
//! schema unread when the store's schema is not `public`), that an alias, a common table
//! expression or a table with the name of a schema made the schema unread, that the placeholders
//! of a template were allowed in fewer places than on main, that `COMMENT ON %I` let an argument
//! say the kind of the object, and that a bare `%I` after `FROM` reaches a catalogue table.
//!
//! Each batch has at most ten cases, with plain synthetic names (`alpha_item`, `tenant` for the
//! store's schema when it is not `public`, `t`, `x`). The server-level test for `RESET` is
//! `modread_tests`, in this crate. No server is needed here.

use crate::sqllint::{SELF_SCHEMA, SqlKind, lint_linked};

fn own() -> Vec<(String, String)> {
    vec![(SELF_SCHEMA.to_string(), "_own_alpha_item".to_string())]
}

/// The problems of `sql`, as `[rule] message` (empty when it passes).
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

// ---- batch 1: RESET ----------------------------------------------------------------------------

#[test]
fn reset_in_a_function_body_is_refused_in_every_form() {
    // `RESET search_path` and `RESET ALL` undo the function's own `SET search_path = {schema},
    // pg_temp`: the connection's path, which holds the store's schema, then finds an unqualified
    // name (measured on the server, owner a superuser and not, round 5: the typed table was emptied).
    for (what, body) in [
        (
            "RESET search_path",
            "RESET search_path; DELETE FROM alpha_item;",
        ),
        ("RESET ALL", "RESET ALL; DELETE FROM alpha_item;"),
        (
            "RESET SESSION AUTHORIZATION",
            "RESET SESSION AUTHORIZATION;",
        ),
        ("RESET statement_timeout", "RESET statement_timeout;"),
        ("RESET lock_timeout", "RESET lock_timeout;"),
        (
            "RESET session_replication_role",
            "RESET session_replication_role;",
        ),
        (
            "RESET after a label and a THEN",
            "IF true THEN RESET search_path; END IF;",
        ),
        (
            "RESET of a quoted name",
            "RESET \"search_path\"; DELETE FROM alpha_item;",
        ),
        (
            "an EXECUTE format of RESET search_path",
            "EXECUTE format('RESET search_path'); DELETE FROM alpha_item;",
        ),
        (
            "an EXECUTE format of RESET ALL",
            "EXECUTE format('RESET ALL');",
        ),
    ] {
        refused_with(what, &function(body), &["setting"]);
    }
}

#[test]
fn reset_in_the_header_of_a_function_and_discard_in_a_body_are_refused() {
    // The header applies its clauses in the order written: `RESET ALL` after the `SET` clause
    // clears it, and the function then runs on the caller's path.
    refused_with(
        "RESET ALL in the header",
        "CREATE FUNCTION {schema}.f() RETURNS void LANGUAGE plpgsql SET search_path = {schema}, pg_temp RESET ALL AS $$ BEGIN DELETE FROM alpha_item; END $$;",
        &["setting"],
    );
    refused_with(
        "RESET search_path in the header",
        "CREATE FUNCTION {schema}.f() RETURNS void LANGUAGE plpgsql SET search_path = {schema}, pg_temp RESET search_path AS $$ BEGIN NULL; END $$;",
        &["setting"],
    );
    refused_with(
        "DISCARD ALL in a body (the server refuses it in a function too)",
        &function("DISCARD ALL;"),
        &["statement-kind"],
    );
}

#[test]
fn a_column_or_a_variable_named_reset_is_not_a_reset() {
    passes(
        "a column named reset, set by UPDATE",
        &function("UPDATE {schema}.t SET reset = true WHERE id = 1;"),
    );
    passes(
        "a column named reset, read",
        &function("PERFORM 1 FROM {schema}.t WHERE t.reset = true;"),
    );
    passes(
        "a function that sets its own search_path and does no reset",
        &function("DELETE FROM {schema}.t;"),
    );
}

// ---- batch 2: a qualifier that is not a schema of the module, wherever it stands -------------------

const TENANT: &str = "tenant.alpha_item";

#[test]
fn a_relation_in_the_schema_of_the_store_is_refused_after_a_comma_that_follows_an_on_condition() {
    // With the typed table in a schema called `tenant` (the store's schema is not always
    // `public`), the lint knew the name only after a relation word, and `ON` ended the walk back.
    for (what, sql) in [
        (
            "a comma after the ON of a JOIN",
            format!(
                "INSERT INTO {{schema}}.t SELECT a.id FROM {{schema}}.a a JOIN {{schema}}.b b ON b.id = a.id, {TENANT} x;"
            ),
        ),
        (
            "the same in a function body",
            format!(
                "CREATE FUNCTION {{schema}}.f() RETURNS void LANGUAGE plpgsql SET search_path = {{schema}}, pg_temp AS $$ BEGIN INSERT INTO {{schema}}.t SELECT a.id FROM {{schema}}.a a JOIN {{schema}}.b b ON b.id = a.id, {TENANT} x; END $$;"
            ),
        ),
        (
            "the same in a CTE",
            format!(
                "WITH c AS (SELECT a.id FROM {{schema}}.a a JOIN {{schema}}.b b ON b.id = a.id, {TENANT} x) INSERT INTO {{schema}}.t SELECT id FROM c;"
            ),
        ),
        (
            "the same in a view",
            format!(
                "CREATE VIEW {{schema}}.v AS SELECT a.id, x.email FROM {{schema}}.a a JOIN {{schema}}.b b ON b.id = a.id, {TENANT} x;"
            ),
        ),
        (
            "DELETE ... USING ... ON ..., table",
            format!(
                "DELETE FROM {{schema}}.t USING {{schema}}.a a JOIN {{schema}}.b b ON b.id = a.id, {TENANT} x WHERE x.id = t.id;"
            ),
        ),
        (
            "UPDATE ... FROM ... ON ..., table",
            format!(
                "UPDATE {{schema}}.t SET n = 1 FROM {{schema}}.a a JOIN {{schema}}.b b ON b.id = a.id, {TENANT} x WHERE x.id = t.id;"
            ),
        ),
        (
            "an EXECUTE format template",
            format!(
                "CREATE FUNCTION {{schema}}.f() RETURNS void LANGUAGE plpgsql SET search_path = {{schema}}, pg_temp AS $$ BEGIN EXECUTE format('INSERT INTO {{schema}}.t SELECT a.id FROM {{schema}}.a a JOIN {{schema}}.b b ON b.id = a.id, {TENANT} x'); END $$;"
            ),
        ),
        (
            "FROM, as the control",
            format!("INSERT INTO {{schema}}.t SELECT x.id FROM {TENANT} x;"),
        ),
        (
            "LIKE, as the control",
            format!("CREATE TABLE {{schema}}.c (LIKE {TENANT});"),
        ),
    ] {
        refused_with(what, &sql, &["outside-schema"]);
    }
}

#[test]
fn a_relation_in_the_schema_of_the_store_is_refused_in_the_positions_that_were_not_read() {
    for (what, sql) in [
        (
            "INHERITS (a.b)",
            format!("CREATE TABLE {{schema}}.c (a int) INHERITS ({TENANT});"),
        ),
        (
            "OWNED BY a.b.c",
            "ALTER SEQUENCE {schema}.s OWNED BY tenant.alpha_item.id;".to_string(),
        ),
        (
            "ANALYZE in a list",
            format!("ANALYZE {{schema}}.t, {TENANT};"),
        ),
        (
            "a column of the row type of the typed table",
            format!(
                "CREATE FUNCTION {{schema}}.f(a {TENANT}) RETURNS void LANGUAGE sql SET search_path = {{schema}}, pg_temp AS $$ SELECT 1 $$;"
            ),
        ),
        (
            "RETURNS SETOF the typed table",
            format!(
                "CREATE FUNCTION {{schema}}.f() RETURNS SETOF {TENANT} LANGUAGE sql SET search_path = {{schema}}, pg_temp AS $$ SELECT 1 $$;"
            ),
        ),
        (
            "a cast to the typed table's row type",
            format!("INSERT INTO {{schema}}.t SELECT (a::text)::{TENANT} FROM {{schema}}.a;"),
        ),
        (
            "a function call qualified with a schema",
            "INSERT INTO {schema}.t SELECT tenant.digest(a) FROM {schema}.a;".to_string(),
        ),
        (
            "a column of a typed table read by a qualifier that nothing defines",
            "UPDATE {schema}.t SET n = tenant.alpha_item.id;".to_string(),
        ),
    ] {
        refused_with(what, &sql, &["outside-schema"]);
    }
}

#[test]
fn a_qualifier_that_the_statement_defines_is_still_a_column_qualifier() {
    // What a step writes every day must pass: the qualifier is an alias, a table of the module, a
    // common table expression, a record variable or a label.
    for (what, sql) in [
        (
            "an alias",
            "INSERT INTO {schema}.t SELECT a.id FROM {schema}.a a JOIN {schema}.b b ON b.id = a.id;"
                .to_string(),
        ),
        (
            "the table's own name",
            "UPDATE {schema}.t SET n = 1 FROM {schema}.a WHERE a.id = t.id;".to_string(),
        ),
        (
            "a CTE after a comma",
            "WITH x AS (SELECT 1 AS a), y AS (SELECT 2 AS b) UPDATE {schema}.t SET a = x.a FROM x, y WHERE t.b = y.b;"
                .to_string(),
        ),
        (
            "EXCLUDED, NEW and OLD",
            "INSERT INTO {schema}.t (id, n) SELECT id, n FROM {schema}.a ON CONFLICT (id) DO UPDATE SET n = excluded.n;"
                .to_string(),
        ),
        (
            "a record variable, a loop variable and a label",
            function(
                "FOR r IN SELECT id FROM {schema}.a LOOP UPDATE {schema}.t SET n = r.id; END LOOP;",
            ),
        ),
        (
            "a record declared after another variable",
            "CREATE FUNCTION {schema}.f() RETURNS void LANGUAGE plpgsql SET search_path = {schema}, pg_temp AS $$ DECLARE n int; r record; BEGIN SELECT id INTO r FROM {schema}.a LIMIT 1; UPDATE {schema}.t SET n = r.id; END $$;"
                .to_string(),
        ),
        (
            "a block label",
            "CREATE FUNCTION {schema}.f() RETURNS void LANGUAGE plpgsql SET search_path = {schema}, pg_temp AS $$ <<outer>> DECLARE v int := 1; BEGIN UPDATE {schema}.t SET n = outer.v; END $$;"
                .to_string(),
        ),
        (
            "a table of the search path in a body",
            function("UPDATE tag SET n = tag.n + 1 WHERE tag.item = 'x'; PERFORM 1 FROM {schema}.t;"),
        ),
    ] {
        passes(what, &sql);
    }
}

// ---- batch 3: a name of a schema that obop knows is a schema wherever it stands ----------------------

#[test]
fn a_cte_a_table_or_an_alias_with_the_name_of_a_schema_does_not_hide_the_schema() {
    // The old exemption for a qualifier that "the text defines" covered any name that stood after a
    // word that is not a relation word. The names `public`, `pg_*`, `mod_*` and `obop*` are read as
    // schemas everywhere now.
    for (what, sql) in [
        (
            "a CTE called public",
            "WITH public AS (SELECT 1) DELETE FROM public.alpha_item;".to_string(),
        ),
        (
            "a CTE called public over a table of the module",
            "WITH x AS (SELECT 1 FROM {schema}.public) DELETE FROM public.alpha_item;".to_string(),
        ),
        (
            "an alias called public after a quoted name",
            "DELETE FROM {schema}.t \"x\" public USING public.alpha_item;".to_string(),
        ),
        (
            "AS public",
            "DELETE FROM public.alpha_item USING {schema}.t AS public;".to_string(),
        ),
        (
            "AS public in a function body",
            function("DELETE FROM public.alpha_item USING {schema}.tag AS public;"),
        ),
        (
            "a table of the module called public",
            "DELETE FROM public.alpha_item USING {schema}.public;".to_string(),
        ),
        (
            "an alias called pg_catalog",
            "SELECT 1; INSERT INTO {schema}.t SELECT x.oid FROM {schema}.a AS pg_catalog, pg_catalog.pg_class x;"
                .to_string(),
        ),
        (
            "a view over the typed table made through the alias",
            "CREATE VIEW {schema}.leak AS SELECT x.id, x.email FROM public.alpha_item x, {schema}.tag AS public;"
                .to_string(),
        ),
    ] {
        refused_with(what, &sql, &["outside-schema"]);
    }
}

#[test]
fn an_alias_with_the_name_of_the_stores_own_schema_is_the_capability_that_remains() {
    // The lint does not know the name of the store's schema when it is not `public`. A name that
    // the statement itself defines (an alias, a bare table of the search path) is read as a
    // column's qualifier, so `AS tenant` hides the schema `tenant`. The record says so (Decision 18
    // (g) and (m)): it is an owner-role capability (Decision 11), and this test pins it. If it goes
    // red because the write is refused, change the record and this test.
    passes(
        "an alias that is also the name of the store's schema",
        "DELETE FROM tenant.alpha_item USING {schema}.t AS tenant;",
    );
}

// ---- batch 4: the placeholders of a template -------------------------------------------------------

#[test]
fn the_ordinary_templates_that_main_accepted_pass_again() {
    for (what, tpl) in [
        (
            "RENAME TO %I",
            "EXECUTE format('ALTER TABLE {schema}.t RENAME TO %I', 'u');",
        ),
        (
            "ADD COLUMN ... DEFAULT %L",
            "EXECUTE format('ALTER TABLE {schema}.t ADD COLUMN c text DEFAULT %L', 'x');",
        ),
        (
            "BETWEEN %L AND %L",
            "EXECUTE format('DELETE FROM {schema}.t WHERE n BETWEEN %L AND %L', 1, 9);",
        ),
        (
            "ILIKE %L",
            "EXECUTE format('DELETE FROM {schema}.t WHERE name ILIKE %L', 'a%');",
        ),
        (
            "an operator before %L",
            "EXECUTE format('DELETE FROM {schema}.t WHERE name ~ %L', '^a');",
        ),
        (
            "ANY (ARRAY[%L, %L])",
            "EXECUTE format('DELETE FROM {schema}.t WHERE name = ANY (ARRAY[%L, %L])', 'a', 'b');",
        ),
        (
            "DATE %L",
            "EXECUTE format('DELETE FROM {schema}.t WHERE d < DATE %L', '2020-01-01');",
        ),
        (
            "RESTART WITH %L",
            "EXECUTE format('ALTER SEQUENCE {schema}.s RESTART WITH %L', 5);",
        ),
        (
            "RENAME COLUMN %I TO %I",
            "EXECUTE format('ALTER TABLE {schema}.t RENAME COLUMN %I TO %I', 'a', 'b');",
        ),
        (
            "!= %L",
            "EXECUTE format('DELETE FROM {schema}.t WHERE name != %L', 'a');",
        ),
    ] {
        passes(what, &function(tpl));
    }
}

#[test]
fn a_placeholder_still_may_not_stand_for_a_word_of_the_statement() {
    // The positions that stay refused: where the language expects a word. `COMMENT ON %I t` made the
    // argument 'schema' the kind of the object (measured, round 5, as a superuser).
    for (what, tpl) in [
        (
            "COMMENT ON %I",
            "EXECUTE format('COMMENT ON %I public IS %L', 'schema', 'x');",
        ),
        (
            "a %I that is the verb",
            "EXECUTE format('%I FROM {schema}.t', 'delete');",
        ),
        (
            "a %I after a word that is not a position",
            "EXECUTE format('ALTER TABLE {schema}.t %I x', 'disable');",
        ),
        (
            "a %I after a literal-only word",
            "EXECUTE format('SELECT 1 FROM {schema}.t WHERE d < DATE %I', 'x');",
        ),
    ] {
        refused_with(what, &function(tpl), &["dynamic-sql"]);
    }
}

#[test]
fn a_bare_placeholder_after_a_relation_word_is_refused_and_one_after_the_schema_passes() {
    // `FROM %I` with the argument 'pg_authid' reads a catalogue table by a name that the lint never
    // sees written (an unqualified name is looked up in `pg_catalog` first). A superuser owner role
    // could copy password hashes into a table of the module (measured, round 5).
    for (what, tpl) in [
        (
            "SELECT ... FROM %I",
            "EXECUTE format('INSERT INTO {schema}.t SELECT rolpassword FROM %I', 'pg_authid');",
        ),
        (
            "JOIN %I",
            "EXECUTE format('INSERT INTO {schema}.t SELECT 1 FROM {schema}.a JOIN %I ON true', 'pg_shadow');",
        ),
        (
            "INSERT INTO %I",
            "EXECUTE format('INSERT INTO %I (a) VALUES (1)', 'alpha_item');",
        ),
        (
            "UPDATE %I",
            "EXECUTE format('UPDATE %I SET a = 1', 'alpha_item');",
        ),
        (
            "DROP TABLE IF EXISTS %I",
            "EXECUTE format('DROP TABLE IF EXISTS %I', 'alpha_item');",
        ),
        (
            "CREATE INDEX ... ON %I",
            "EXECUTE format('CREATE INDEX i ON %I (a)', 'alpha_item');",
        ),
        (
            "REFERENCES %I",
            "EXECUTE format('ALTER TABLE {schema}.t ADD FOREIGN KEY (a) REFERENCES %I (id)', 'alpha_item');",
        ),
    ] {
        refused_with(what, &function(tpl), &["outside-schema"]);
    }
    for (what, tpl) in [
        (
            "FROM {schema}.%I",
            "EXECUTE format('INSERT INTO {schema}.t SELECT a FROM {schema}.%I', 'u');",
        ),
        (
            "CREATE TABLE %I, which is made in the module's schema",
            "EXECUTE format('CREATE TABLE IF NOT EXISTS %I (a int)', 'u');",
        ),
        (
            "CREATE INDEX %I ON {schema}.t",
            "EXECUTE format('CREATE INDEX %I ON {schema}.t (a)', 'i');",
        ),
        (
            "DROP TABLE IF EXISTS {schema}.%I",
            "EXECUTE format('DROP TABLE IF EXISTS {schema}.%I', 'u');",
        ),
    ] {
        passes(what, &function(tpl));
    }
}

// ---- batch 5: the two refusals of the review that were `syntax` ------------------------------------

#[test]
fn a_zero_character_is_the_syntax_refusal_and_a_unicode_escape_for_p_is_read() {
    // The review's two cases came back as `syntax`. In a Rust text, `"\0070"` is a zero character
    // and then `070`: the lint refuses a text with a zero character, with that reason. Written as a
    // backslash and `0070` (the escape of `p`), the same text is read, and the name is `public`.
    let nul = "DELETE FROM U&\"\0070ublic\".alpha_item;";
    let all = found(nul);
    assert!(
        all.iter()
            .any(|p| p.contains("[syntax]") && p.contains("zero character")),
        "{all:?}"
    );
    let escape = "DELETE FROM U&\"\\0070ublic\".alpha_item;";
    refused_with(
        "the escape for p in a quoted name",
        &format!("{escape} INSERT INTO {{schema}}.t VALUES (1);"),
        &["outside-schema"],
    );
    let tpl = "EXECUTE format(U&'DELETE FROM \\0070ublic.alpha_item');";
    refused_with(
        "the escape for p in a template",
        &function(tpl),
        &["outside-schema"],
    );
    let nul_tpl = "EXECUTE format(U&'DELETE FROM \0070ublic.alpha_item');";
    let all = found(&function(nul_tpl));
    assert!(all.iter().any(|p| p.contains("zero character")), "{all:?}");
}
