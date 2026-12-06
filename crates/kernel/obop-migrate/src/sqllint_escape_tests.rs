//! The lint reads the text the server reads (D99 Decision 18, the second fix round): a string
//! with a backslash escape (`E'...'`, `U&'...'`) is decoded before its words are read, a function
//! body written as one is refused, two string constants with a line break between them are one, a
//! row lock on the read view is refused, and the rules that stop a write to the view cannot be
//! dropped or changed by a step. A last test says which ways of building a statement from pieces
//! the lint refuses and which only the database refuses.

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
            .map(|x| format!("[{}] {}", x.rule, x.message))
            .collect(),
    }
}

fn refused_with(what: &str, sql: &str, rules: &[&str]) {
    let all = found(sql);
    assert!(!all.is_empty(), "{what}: the lint passed it\n{sql}");
    let text = all.join(" | ");
    for r in rules {
        assert!(
            text.contains(&format!("[{r}]")),
            "{what}: no [{r}] in {text}\n{sql}"
        );
    }
}

fn passes(what: &str, sql: &str) {
    let all = found(sql);
    assert!(all.is_empty(), "{what}: {}\n{sql}", all.join(" | "));
}

/// A function with the header the lint wants, and `body` as its text, given as a dollar-quoted
/// body.
fn function(body: &str) -> String {
    format!(
        "CREATE FUNCTION {{schema}}.f() RETURNS void LANGUAGE plpgsql SET search_path = {{schema}}, pg_temp AS $$ BEGIN {body} END $$;"
    )
}

/// A function whose body is the single-quoted text `lit` (written as it is, prefix and quotes
/// included).
fn function_lit(lit: &str) -> String {
    format!(
        "CREATE FUNCTION {{schema}}.f() RETURNS void LANGUAGE plpgsql SET search_path = {{schema}}, pg_temp AS {lit};"
    )
}

// ---- the escape strings of the re-review (F2) --------------------------------------------------

#[test]
fn a_function_body_written_with_escapes_is_refused_and_its_words_are_read_as_the_server_reads_them()
{
    // The cases are the bodies of the re-review (n1, n3, n85, n91, n92, n93). Each is refused as a
    // body in an escape form (`escape-body`) and, because the lint decodes the escapes as well,
    // by the rule that the decoded text breaks.
    for (name, lit, rules) in [
        (
            "n1: an E string with an octal escape in the view's name",
            r#"E'BEGIN DELETE FROM _o\167n_alpha_item; END'"#,
            &["escape-body", "import-write"][..],
        ),
        (
            "n3: a U& string with the underscore escaped",
            r#"U&'BEGIN DELETE FROM \005fown_alpha_item; END'"#,
            &["escape-body", "import-write"][..],
        ),
        (
            "n85: a U& string with the six-digit form",
            r#"U&'BEGIN DELETE FROM \+00005fown_alpha_item; END'"#,
            &["escape-body", "import-write"][..],
        ),
        (
            "n91: an E string with the schema's name escaped",
            r#"E'BEGIN DELETE FROM p\165blic.alpha_item; END'"#,
            &["escape-body", "outside-schema"][..],
        ),
        (
            "n92: an E string with EXECUTE escaped",
            r#"E'BEGIN EX\105CUTE $q$DELETE FROM public.alpha_item$q$; END'"#,
            &["escape-body", "dynamic-sql"][..],
        ),
        (
            "n93: an E string with GRANT and the view's name escaped",
            r#"E'BEGIN G\122ANT INSERT, DELETE ON _o\167n_alpha_item TO CURRENT_USER; DELETE FROM _o\167n_alpha_item; END'"#,
            &["escape-body", "grant", "import-write"][..],
        ),
    ] {
        refused_with(name, &function_lit(lit), rules);
    }
}

#[test]
fn a_function_body_in_a_single_quoted_string_with_a_backslash_is_refused_and_a_plain_one_is_not() {
    // The same bodies as plain strings: the backslash is not an escape for the server (the
    // default), and not for the lint. The text has a backslash all the same: refused as a body,
    // so a server that reads it as an escape (a database set up to) does not read another text
    // than the lint.
    refused_with(
        "a plain string with a backslash",
        &function_lit(r#"'BEGIN DELETE FROM _o\167n_alpha_item; END'"#),
        &["escape-body"],
    );
    // A plain body without a backslash is the old form and passes (the words in it are read).
    passes(
        "a plain single-quoted body",
        &function_lit("'BEGIN PERFORM 1; END'"),
    );
    refused_with(
        "a plain single-quoted body that names the view and writes it",
        &function_lit("'BEGIN DELETE FROM _own_alpha_item; END'"),
        &["import-write"],
    );
    // A body in a dollar-quoted text is the way: a backslash in it is a character.
    passes(
        "a dollar-quoted body with a backslash in a string",
        &function(r"PERFORM 'a\b';"),
    );
}

#[test]
fn every_escape_form_the_server_accepts_is_decoded_in_a_string_of_a_body() {
    // Each string is `_own_alpha_item` written with an escape, in a function body that is
    // dollar-quoted. The lint reads the string as the server does, so it names the view.
    for (form, lit) in [
        ("octal", r#"E'\137own_alpha_item'"#),
        ("octal, middle", r#"E'_\157wn_alpha_item'"#),
        ("hex, two digits", r#"E'\x5fown_alpha_item'"#),
        ("hex, upper case", r#"E'\x5Fown_alpha_item'"#),
        ("hex, one digit then a letter", r#"E'_own_alpha_item\x'"#),
        ("unicode, four digits", r#"E'\u005fown_alpha_item'"#),
        ("unicode, eight digits", r#"E'\U0000005fown_alpha_item'"#),
        ("a U& string", r#"U&'\005fown_alpha_item'"#),
        ("a U& string, six digits", r#"U&'\+00005fown_alpha_item'"#),
        (
            "an escaped backslash does not hide it",
            r#"E'\\' || E'_own_alpha_item'"#,
        ),
        (
            "two constants with a line break are one",
            "'_o'\n'wn_alpha_item'",
        ),
        (
            "two constants with a comment and a line break are one",
            "'_o' -- a comment\n   'wn_alpha_item'",
        ),
        ("an E string continued", "E'\\137o'\n'wn_alpha_item'"),
        ("a doubled quote", "E'''' || E'_own_alpha_item'"),
    ] {
        refused_with(
            form,
            &function(&format!("PERFORM {lit};")),
            &["import-write"],
        );
    }
    // The same in a string of a statement of the step itself.
    refused_with(
        "a string of a statement",
        r#"INSERT INTO {schema}.t (x) VALUES (E'_o\167n_alpha_item');"#,
        &["import-write"],
    );
    // What is not an escape stays as written: an escaped backslash, and a plain string, where the
    // backslash is a character (the default). Neither names the view.
    for (form, lit) in [
        (
            "an escaped backslash before the digits",
            r#"E'_o\\167n_alpha_item'"#,
        ),
        ("a plain string", r#"'_o\167n_alpha_item'"#),
        (
            "a break with a block comment is not a continuation",
            "'_o' /* c */ 'wn_alpha_item'",
        ),
        ("no line break, no continuation", "'_o' 'wn_alpha_item'"),
    ] {
        passes(form, &function(&format!("PERFORM {lit};")));
    }
}

#[test]
fn an_escape_in_the_template_of_an_execute_format_is_read() {
    // A template that is an E string: the words in it are the decoded ones.
    refused_with(
        "an escaped schema name in a template",
        &function(r#"EXECUTE format(E'DELETE FROM p\165blic.alpha_item');"#),
        &["outside-schema"],
    );
    refused_with(
        "an escaped GRANT in a template",
        &function(r#"EXECUTE format(E'G\122ANT INSERT ON %I TO %I', 'a', 'b');"#),
        &["grant"],
    );
    refused_with(
        "the view in a template",
        &function(r#"EXECUTE format(E'DELETE FROM _o\167n_alpha_item');"#),
        &["import-write"],
    );
    // A template that is written in pieces is not a literal: dynamic SQL.
    refused_with(
        "a template built with a concatenation",
        &function("EXECUTE format('DELETE FROM ' || 'x');"),
        &["dynamic-sql"],
    );
}

#[test]
fn a_setting_that_changes_how_a_backslash_reads_is_refused() {
    // The lint reads a backslash in a plain string as a character, which holds while
    // standard_conforming_strings is on. A function may not turn it off (header or body).
    for (what, sql) in [
        (
            "in the header",
            "CREATE FUNCTION {schema}.f() RETURNS void LANGUAGE plpgsql SET search_path = {schema}, pg_temp SET standard_conforming_strings = off AS $$ BEGIN PERFORM 1; END $$;"
                .to_string(),
        ),
        (
            "in the body",
            function("SET LOCAL standard_conforming_strings = off;"),
        ),
        (
            "built with set_config",
            function("PERFORM set_config('standard_conforming_strings', 'off', true);"),
        ),
        (
            "in a template",
            function("EXECUTE format('SET LOCAL standard_conforming_strings = off');"),
        ),
    ] {
        refused_with(what, &sql, &[]);
    }
    refused_with(
        "the header, by its rule",
        "CREATE FUNCTION {schema}.f() RETURNS void LANGUAGE plpgsql SET search_path = {schema}, pg_temp SET standard_conforming_strings = off AS $$ BEGIN PERFORM 1; END $$;",
        &["setting"],
    );
    // The switch that turns the rules off for the session is refused in every place too.
    for (what, sql) in [
        (
            "in the header",
            "CREATE FUNCTION {schema}.f() RETURNS void LANGUAGE plpgsql SET search_path = {schema}, pg_temp SET session_replication_role = replica AS $$ BEGIN PERFORM 1; END $$;"
                .to_string(),
        ),
        (
            "in the body",
            function("SET LOCAL session_replication_role = replica;"),
        ),
        (
            "in a template",
            function("EXECUTE format('SET LOCAL session_replication_role = replica');"),
        ),
        (
            "built with set_config",
            function("PERFORM set_config('session_replication_role', 'replica', true);"),
        ),
        (
            "as a statement of the step",
            "SET LOCAL session_replication_role = replica;".to_string(),
        ),
    ] {
        refused_with(what, &sql, &[]);
    }
}

// ---- row locks (F3) ----------------------------------------------------------------------------

#[test]
fn a_row_lock_on_the_view_of_a_model_is_refused_with_a_rule_that_says_what_to_do() {
    for (what, sql) in [
        (
            "for update",
            "INSERT INTO {schema}.t (id) SELECT id FROM {schema}._own_alpha_item FOR UPDATE;",
        ),
        (
            "for share",
            "INSERT INTO {schema}.t (id) SELECT id FROM _own_alpha_item FOR SHARE;",
        ),
        (
            "for no key update",
            "INSERT INTO {schema}.t (id) SELECT id FROM {schema}._own_alpha_item FOR NO KEY UPDATE;",
        ),
        (
            "for key share",
            "INSERT INTO {schema}.t (id) SELECT id FROM {schema}._own_alpha_item FOR KEY SHARE;",
        ),
        (
            "for share of two relations",
            "INSERT INTO {schema}.t (id) SELECT a.id FROM {schema}.t a, {schema}._own_alpha_item b FOR SHARE OF a, b;",
        ),
        (
            "for share of the other relation only",
            "INSERT INTO {schema}.t (id) SELECT a.id FROM {schema}.t a, _own_alpha_item b FOR SHARE OF a;",
        ),
        (
            "with a nowait",
            "INSERT INTO {schema}.t (id) SELECT id FROM _own_alpha_item FOR UPDATE NOWAIT;",
        ),
        (
            "lower case, in a view's text",
            "CREATE VIEW {schema}.v AS SELECT id FROM _own_alpha_item for update;",
        ),
    ] {
        refused_with(what, sql, &["row-lock"]);
    }
    refused_with(
        "in a function body",
        &function("PERFORM id FROM _own_alpha_item FOR UPDATE;"),
        &["row-lock"],
    );
    let e =
        found("INSERT INTO {schema}.t (id) SELECT id FROM _own_alpha_item FOR UPDATE;").join(" | ");
    assert!(
        e.contains("locks rows (FOR UPDATE)")
            && e.contains("holds up the model's own commands")
            && e.contains("Read without the locking clause"),
        "{e}"
    );
    // A read without a lock, a FOR of a loop and a lock on a table of the module pass.
    passes(
        "a plain read",
        "INSERT INTO {schema}.t (id) SELECT id FROM _own_alpha_item;",
    );
    passes(
        "a loop over the view",
        &function("FOR r IN SELECT id FROM _own_alpha_item LOOP PERFORM r.id; END LOOP;"),
    );
    passes(
        "a lock on a table of the module, in another statement",
        "INSERT INTO {schema}.t (id) SELECT id FROM {schema}.u FOR UPDATE; INSERT INTO {schema}.t (id) SELECT id FROM _own_alpha_item;",
    );
}

// ---- the rules that stop a write to the view cannot be changed by a step (F1) ------------------

#[test]
fn a_step_cannot_drop_change_disable_or_make_a_rule_on_the_view_or_on_a_view_over_it() {
    for (what, sql) in [
        (
            "drop rule",
            "DROP RULE obop_own_no_delete ON {schema}._own_alpha_item;",
        ),
        (
            "drop rule if exists, unqualified",
            "DROP RULE IF EXISTS obop_own_no_insert ON _own_alpha_item;",
        ),
        (
            "create or replace rule with the same name",
            "CREATE OR REPLACE RULE obop_own_no_update AS ON UPDATE TO {schema}._own_alpha_item DO INSTEAD UPDATE {schema}.t SET id = id;",
        ),
        (
            "create a rule that does also",
            "CREATE RULE r AS ON INSERT TO {schema}._own_alpha_item DO ALSO NOTHING;",
        ),
        (
            "alter rule",
            "ALTER RULE obop_own_no_delete ON {schema}._own_alpha_item RENAME TO x;",
        ),
        (
            "disable rule",
            "ALTER TABLE {schema}._own_alpha_item DISABLE RULE obop_own_no_delete;",
        ),
        (
            "enable replica rule",
            "ALTER TABLE {schema}._own_alpha_item ENABLE REPLICA RULE obop_own_no_delete;",
        ),
        (
            "disable all triggers",
            "ALTER TABLE {schema}._own_alpha_item DISABLE TRIGGER ALL;",
        ),
        (
            "a rule on a view over the view",
            "CREATE RULE r AS ON INSERT TO {schema}.w DO INSTEAD INSERT INTO {schema}.t (id) VALUES ('x');",
        ),
        (
            "a rule of obop's name on a table of the module",
            "CREATE RULE obop_own_no_delete AS ON DELETE TO {schema}.t DO INSTEAD NOTHING;",
        ),
    ] {
        refused_with(what, sql, &[]);
    }
    // The same in a function body, where the owner role would run it when a statement of a step
    // makes the function run.
    for (what, body) in [
        (
            "drop rule",
            "DROP RULE obop_own_no_delete ON {schema}._own_alpha_item;",
        ),
        (
            "disable rule",
            "ALTER TABLE {schema}._own_alpha_item DISABLE RULE obop_own_no_delete;",
        ),
        (
            "create rule",
            "CREATE OR REPLACE RULE obop_own_no_delete AS ON DELETE TO {schema}.t DO INSTEAD NOTHING;",
        ),
        (
            "a template that drops it",
            "EXECUTE format('DROP RULE obop_own_no_delete ON %I', 'x');",
        ),
    ] {
        refused_with(what, &function(body), &[]);
    }
    // Rules of the module's own tables, which have nothing to do with obop's, are not a
    // `CREATE RULE` that the lint allows either (rules are not among the kinds of object a step
    // makes): the rule is the same for every module.
    refused_with(
        "the kind of statement",
        "CREATE RULE r AS ON INSERT TO {schema}.t DO INSTEAD NOTHING;",
        &["statement-kind"],
    );
}

// ---- what the lint refuses and what only the database refuses (F2, the honest list) -------------

#[test]
fn the_ways_to_build_a_statement_from_pieces_say_which_the_lint_refuses() {
    // Refused by the lint, under the rule `dynamic-sql`.
    for (form, sql) in [
        ("a DO block", "DO $$ BEGIN PERFORM 1; END $$;".to_string()),
        (
            "an EXECUTE of a concatenation",
            function("EXECUTE 'DELETE FROM ' || quote_ident('x');"),
        ),
        ("an EXECUTE of a variable", function("EXECUTE stmt;")),
        (
            "an EXECUTE of format with a template that is a variable",
            function("EXECUTE format(tpl, 'x');"),
        ),
        (
            "an EXECUTE of format with %s in the template",
            function("EXECUTE format('DELETE FROM %s', 'x');"),
        ),
        (
            "an EXECUTE of a dollar-quoted text",
            function("EXECUTE $q$DELETE FROM x$q$;"),
        ),
        (
            "query_to_xml, which runs the text it is given",
            "INSERT INTO {schema}.t (x) SELECT query_to_xml('select 1', true, false, '')::text;"
                .to_string(),
        ),
        ("a top-level EXECUTE", "EXECUTE foo;".to_string()),
        // Added in the third fix round (`sqllint_round3_tests`): `function` and `procedure` are
        // names of variables, and the words of a statement can be built with `%I`.
        (
            "EXECUTE function, a variable of that name",
            "CREATE FUNCTION {schema}.f() RETURNS void LANGUAGE plpgsql SET search_path = {schema}, pg_temp AS $$ DECLARE function text := 'x'; BEGIN EXECUTE function; END $$;"
                .to_string(),
        ),
        (
            "EXECUTE procedure, a variable of that name",
            "CREATE FUNCTION {schema}.f() RETURNS void LANGUAGE plpgsql SET search_path = {schema}, pg_temp AS $$ DECLARE procedure text := 'x'; BEGIN EXECUTE procedure; END $$;"
                .to_string(),
        ),
        (
            "a statement made only of placeholders (quote_ident leaves drop and rule bare)",
            function("EXECUTE format('%I %I %I ON %I.%I', 'drop', 'rule', 'r', 's', 'v');"),
        ),
        (
            "a function of the module named format, which format() would call",
            "CREATE FUNCTION {schema}.format(a text, b text) RETURNS text LANGUAGE sql SET search_path = {schema}, pg_temp AS $$ SELECT b $$;"
                .to_string(),
        ),
    ] {
        refused_with(form, &sql, &["dynamic-sql"]);
    }
    // Passed by the lint: the statement is built in a value that the lint does not follow (a
    // concatenation, chr(), a decoded hex text, a variable that holds a built name, a name given
    // to format as an argument). The lint reads words, not values. What stops these is the
    // database: no write right for the owner on the view, and the rules on it
    // (`modread_tests` in obop-storage, `a_step_that_gets_past_the_lint_...` here).
    for (form, sql) in [
        (
            "a name built with a concatenation, an argument of format",
            function("EXECUTE format('DELETE FROM {schema}.%I', '_o' || 'wn_alpha_item');"),
        ),
        (
            "a name built with chr()",
            function("EXECUTE format('DELETE FROM {schema}.%I', chr(95) || 'own_alpha_item');"),
        ),
        (
            "a name built from hex text",
            function(
                "EXECUTE format('DELETE FROM {schema}.%I', convert_from(decode('5f6f776e5f616c7068615f6974656d', 'hex'), 'utf8'));",
            ),
        ),
        (
            "a name in a variable",
            "CREATE FUNCTION {schema}.f() RETURNS void LANGUAGE plpgsql SET search_path = {schema}, pg_temp AS $$ DECLARE n text; BEGIN n := '_o' || 'wn_alpha_item'; EXECUTE format('DELETE FROM {schema}.%I', n); END $$;"
                .to_string(),
        ),
        (
            "a name built by format itself",
            function("EXECUTE format('DELETE FROM {schema}.%I', format('%s%s', '_o', 'wn_alpha_item'));"),
        ),
    ] {
        passes(form, &sql);
    }
}

// ---- a function made inside a function body ----------------------------------------------------

#[test]
fn a_dollar_quoted_text_inside_a_function_body_is_read_for_the_view_and_for_every_rule() {
    // A function body may hold a statement that makes another function, whose body is a text of
    // its own: the words of that text are read like the others.
    let inner = "CREATE FUNCTION {schema}.g() RETURNS void LANGUAGE plpgsql SET search_path = {schema}, pg_temp AS $b$ BEGIN DELETE FROM _own_alpha_item; END $b$;";
    refused_with(
        "a nested function that writes the view",
        &function(inner),
        &["import-write"],
    );
    refused_with(
        "a nested text that grants",
        &function(
            "CREATE FUNCTION {schema}.g() RETURNS void LANGUAGE plpgsql SET search_path = {schema}, pg_temp AS $b$ BEGIN GRANT ALL ON {schema}.t TO PUBLIC; END $b$;",
        ),
        &["grant"],
    );
    refused_with(
        "a nested text that names the schema of the server",
        &function(
            "CREATE FUNCTION {schema}.g() RETURNS void LANGUAGE plpgsql SET search_path = {schema}, pg_temp AS $b$ BEGIN DELETE FROM public.alpha_item; END $b$;",
        ),
        &["outside-schema"],
    );
    // A text that is only a text still passes.
    passes(
        "a text in a RAISE",
        &function("RAISE NOTICE $m$ this is only text with GRANT in it $m$;"),
    );
}
