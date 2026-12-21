//! D99 Decision 11, amended: what the SQL lint does with the forms that the SQL lanes of a
//! customer write. Each group says what the lint does and why. Every case is listed with what it
//! must give, and a group reports all the cases that differ at once.

use crate::sqllint::{SqlKind, lint, lint_for};

/// What a case must give.
#[derive(Clone, Copy)]
enum Is {
    Pass,
    /// Refused, and this rule is among the problems.
    Refused(&'static str),
}
use Is::{Pass, Refused};

/// Lint every case as a step of the module `notes` and say which ones differ.
fn check(cases: &[(&str, String, Is)]) {
    let mut wrong = Vec::new();
    for (what, sql, want) in cases {
        let got = lint_for("notes", sql, SqlKind::Sql);
        let fine = match (&got, want) {
            (Ok(_), Pass) => true,
            (Err(p), Refused(rule)) => p.iter().any(|x| x.rule == *rule),
            _ => false,
        };
        if !fine {
            let said = match got {
                Ok(_) => "passed".to_string(),
                Err(p) => p
                    .iter()
                    .map(|x| x.to_string())
                    .collect::<Vec<_>>()
                    .join(" | "),
            };
            let wanted = match want {
                Pass => "to pass".to_string(),
                Refused(r) => format!("rule {r}"),
            };
            wrong.push(format!("{what}: wanted {wanted}; it {said}\n    {sql}"));
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

fn s(x: &str) -> String {
    x.to_string()
}

/// A trigger-style function whose body is `body`.
fn body(b: &str) -> String {
    format!(
        "CREATE FUNCTION {{schema}}.f() RETURNS void LANGUAGE plpgsql SET search_path = {{schema}}, pg_temp AS $$ BEGIN {b} END $$"
    )
}

/// A function with one more clause in its header.
fn header(clause: &str) -> String {
    format!(
        "CREATE FUNCTION {{schema}}.f() RETURNS int LANGUAGE sql SET search_path = {{schema}}, pg_temp {clause} AS $$ SELECT 1 $$"
    )
}

// ---- set_config -------------------------------------------------------------------------------

#[test]
fn set_config_is_allowed_for_a_setting_of_the_modules_own_that_ends_with_the_transaction() {
    check(&[
        // The form a guard needs: a function that lifts an append-only rule for its own
        // transaction, and a statement that does it for one DELETE.
        (
            "in a function body",
            body("PERFORM set_config('mod_notes.retention', 'on', true);"),
            Pass,
        ),
        (
            "the value is any expression",
            body(
                "PERFORM set_config('mod_notes.retention', coalesce(current_setting('mod_notes.mode', true), 'off') || '!', true);",
            ),
            Pass,
        ),
        (
            "an array in the value does not end the argument at its comma",
            body("PERFORM set_config('mod_notes.ids', (ARRAY['a', 'b'])[1], true);"),
            Pass,
        ),
        (
            "in a WITH that leads to a DELETE",
            s(
                "WITH f AS (SELECT set_config('mod_notes.retention', 'on', true) AS v) DELETE FROM {schema}.t USING f WHERE f.v = 'on'",
            ),
            Pass,
        ),
        (
            "an INSERT that selects it",
            s("INSERT INTO {schema}.t (a) SELECT set_config('mod_notes.retention', 'on', true)"),
            Pass,
        ),
        (
            "the server folds the case of a setting's name",
            body("PERFORM SET_CONFIG('MOD_NOTES.Retention_2', 'on', TRUE);"),
            Pass,
        ),
        (
            "a quoted function name is the same function",
            body(r#"PERFORM "set_config"('mod_notes.retention', 'on', true);"#),
            Pass,
        ),
        // A guard reads the setting; reading is not refused.
        (
            "current_setting is a read",
            body("IF current_setting('mod_notes.retention', true) = 'on' THEN RETURN; END IF;"),
            Pass,
        ),
    ]);
}

#[test]
fn set_config_is_refused_for_every_other_name_and_every_other_shape() {
    let sc = |args: &str| body(&format!("PERFORM set_config({args});"));
    check(&[
        // A name outside the module's namespace: a built-in setting, a setting of obop (the
        // record context and the history switch), another module's, or no namespace at all.
        (
            "role",
            sc("'role', 'postgres', true"),
            Refused("outside-schema"),
        ),
        (
            "search_path",
            sc("'search_path', 'public', true"),
            Refused("outside-schema"),
        ),
        (
            "statement_timeout",
            sc("'statement_timeout', '0', true"),
            Refused("outside-schema"),
        ),
        (
            "session_replication_role",
            sc("'session_replication_role', 'replica', true"),
            Refused("outside-schema"),
        ),
        (
            "obop.ctx",
            sc("'obop.ctx', '{}', true"),
            Refused("outside-schema"),
        ),
        (
            "obop.history_maint",
            sc("'obop.history_maint', 'on', true"),
            Refused("outside-schema"),
        ),
        (
            "another module",
            sc("'mod_other.retention', 'on', true"),
            Refused("outside-schema"),
        ),
        (
            "a module whose id starts the same",
            sc("'mod_notes_x.retention', 'on', true"),
            Refused("outside-schema"),
        ),
        (
            "no dot",
            sc("'mod_notes', 'on', true"),
            Refused("outside-schema"),
        ),
        (
            "nothing after the dot",
            sc("'mod_notes.', 'on', true"),
            Refused("outside-schema"),
        ),
        (
            "two dots",
            sc("'mod_notes.a.b', 'on', true"),
            Refused("outside-schema"),
        ),
        (
            "a name that starts with a digit",
            sc("'mod_notes.1a', 'on', true"),
            Refused("outside-schema"),
        ),
        (
            "a space in the name",
            sc("'mod_notes.a b', 'on', true"),
            Refused("outside-schema"),
        ),
        (
            "a backslash in the name",
            sc(r"E'mod_notes.a\\x', 'on', true"),
            Refused("outside-schema"),
        ),
        (
            // `\x` with no digit after it is the letter x for the server's scanner, so the name
            // below is `mod_notes.ax`, a setting of the module's own: the lint reads the decoded
            // name (the second fix round), as the server does.
            "an escape that decodes to a plain name of the module's own",
            sc(r"E'mod_notes.a\x', 'on', true"),
            Pass,
        ),
        (
            "an escape that decodes to the name of a setting of the server",
            sc(r"E'\162ole', 'x', true"),
            Refused("outside-schema"),
        ),
        // The name is not a plain literal: it could be any setting at run time.
        ("a parameter", sc("n, 'on', true"), Refused("setting")),
        (
            "a built name",
            sc("'mod_notes.' || n, 'on', true"),
            Refused("setting"),
        ),
        (
            "a cast name",
            sc("'mod_notes.a'::text, 'on', true"),
            Refused("setting"),
        ),
        (
            "a dollar-quoted name",
            sc("$q$mod_notes.a$q$, 'on', true"),
            Refused("setting"),
        ),
        (
            "a formatted name",
            sc("format('mod_notes.%s', n), 'on', true"),
            Refused("setting"),
        ),
        // The third argument is the word true: the value ends with the transaction.
        (
            "false",
            sc("'mod_notes.a', 'on', false"),
            Refused("setting"),
        ),
        (
            "a parameter for the scope",
            sc("'mod_notes.a', 'on', n"),
            Refused("setting"),
        ),
        (
            "a quoted true",
            sc("'mod_notes.a', 'on', 'true'"),
            Refused("setting"),
        ),
        (
            "an expression for the scope",
            sc("'mod_notes.a', 'on', 1 = 1"),
            Refused("setting"),
        ),
        (
            "two arguments",
            sc("'mod_notes.a', 'on'"),
            Refused("setting"),
        ),
        (
            "four arguments",
            sc("'mod_notes.a', 'on', true, 1"),
            Refused("setting"),
        ),
        (
            "an empty value",
            sc("'mod_notes.a', , true"),
            Refused("setting"),
        ),
        // Not the server's function.
        (
            "with a schema in front",
            sc("'mod_notes.a', 'on', true").replace("set_config", "{schema}.set_config"),
            Refused("outside-schema"),
        ),
        (
            "in pg_catalog",
            sc("'mod_notes.a', 'on', true").replace("set_config", "pg_catalog.set_config"),
            Refused("outside-schema"),
        ),
        (
            "a function of the module's own with that name",
            s(
                "CREATE FUNCTION {schema}.set_config(a text, b text, c boolean) RETURNS text LANGUAGE sql SET search_path = {schema}, pg_temp AS $$ SELECT 1 $$",
            ),
            Refused("outside-schema"),
        ),
        (
            "not called",
            s("INSERT INTO {schema}.t (set_config) VALUES (1)"),
            Refused("setting"),
        ),
        // An inner call is read as a call of its own.
        (
            "a call inside the value",
            sc("'mod_notes.a', set_config('role', 'x', false), true"),
            Refused("outside-schema"),
        ),
        // The text of an EXECUTE format is read too: a name that format builds is not a literal.
        (
            "a name from format()",
            body("EXECUTE format('SELECT set_config(%L, ''on'', true)', n);"),
            Refused("outside-schema"),
        ),
        // A step cannot be a bare SELECT.
        (
            "a bare SELECT",
            s("SELECT set_config('mod_notes.a', 'on', true)"),
            Refused("statement-kind"),
        ),
    ]);
}

#[test]
fn without_a_module_every_set_config_is_refused() {
    let sql = "INSERT INTO {schema}.t (a) SELECT set_config('mod_notes.retention', 'on', true)";
    let p = lint(sql, SqlKind::Sql).unwrap_err();
    assert!(p.iter().any(|x| x.rule == "outside-schema"), "{p:?}");
    assert!(lint_for("notes", sql, SqlKind::Sql).is_ok());
    // Another module's id makes the same text another module's: refused.
    assert!(lint_for("other", sql, SqlKind::Sql).is_err());
}

// ---- partitions -------------------------------------------------------------------------------

#[test]
fn partitioned_tables_pass_when_every_name_is_the_modules_own() {
    check(&[
        // `PARTITION BY` is a clause of the table, and `PARTITION OF` names the parent: the
        // lint reads the parent like any other relation, so it must be `{schema}.name`. The
        // lint does not know what a partition key is for; PostgreSQL decides what is valid.
        (
            "PARTITION BY RANGE",
            s(
                "CREATE TABLE {schema}.obs (id bigint, d date NOT NULL, PRIMARY KEY (id, d)) PARTITION BY RANGE (d)",
            ),
            Pass,
        ),
        (
            "PARTITION BY LIST and HASH",
            s(
                "CREATE TABLE {schema}.a (k text, n int) PARTITION BY LIST (k);\nCREATE TABLE {schema}.b (k text, n int) PARTITION BY HASH (n)",
            ),
            Pass,
        ),
        (
            "PARTITION OF with bounds",
            s(
                "CREATE TABLE {schema}.obs_2026 PARTITION OF {schema}.obs FOR VALUES FROM ('2026-01-01') TO ('2027-01-01')",
            ),
            Pass,
        ),
        (
            "PARTITION OF DEFAULT",
            s("CREATE TABLE {schema}.obs_other PARTITION OF {schema}.obs DEFAULT"),
            Pass,
        ),
        (
            "PARTITION OF with a partition key of its own (sub-partitions)",
            s(
                "CREATE TABLE {schema}.obs_l PARTITION OF {schema}.obs FOR VALUES IN ('a') PARTITION BY RANGE (d)",
            ),
            Pass,
        ),
        (
            "PARTITION OF with a hash bound",
            s(
                "CREATE TABLE IF NOT EXISTS {schema}.h0 PARTITION OF {schema}.h FOR VALUES WITH (MODULUS 4, REMAINDER 0)",
            ),
            Pass,
        ),
        (
            "ATTACH and DETACH",
            s(
                "ALTER TABLE {schema}.obs ATTACH PARTITION {schema}.x FOR VALUES FROM (1) TO (2);\nALTER TABLE {schema}.obs DETACH PARTITION {schema}.x",
            ),
            Pass,
        ),
        (
            "a row trigger on the partitioned parent",
            s(
                "CREATE TRIGGER g BEFORE INSERT OR UPDATE OF d ON {schema}.obs FOR EACH ROW EXECUTE FUNCTION {schema}.f()",
            ),
            Pass,
        ),
        (
            "a unique index on the parent",
            s("CREATE UNIQUE INDEX obs_u ON {schema}.obs (id, d)"),
            Pass,
        ),
    ]);
}

#[test]
fn a_partition_of_another_schemas_table_is_refused() {
    check(&[
        (
            "PARTITION OF public",
            s("CREATE TABLE {schema}.p PARTITION OF public.t DEFAULT"),
            Refused("outside-schema"),
        ),
        (
            "PARTITION OF another module",
            s("CREATE TABLE {schema}.p PARTITION OF mod_other.t DEFAULT"),
            Refused("outside-schema"),
        ),
        (
            "PARTITION OF any other schema",
            s("CREATE TABLE {schema}.p PARTITION OF other.t DEFAULT"),
            Refused("outside-schema"),
        ),
        (
            "PARTITION OF obop's own table",
            s("CREATE TABLE {schema}.p PARTITION OF obop_record DEFAULT"),
            Refused("outside-schema"),
        ),
        (
            "ATTACH of another schema's table",
            s("ALTER TABLE {schema}.obs ATTACH PARTITION other.x DEFAULT"),
            Refused("outside-schema"),
        ),
        (
            "DETACH of another schema's table",
            s("ALTER TABLE {schema}.obs DETACH PARTITION other.x"),
            Refused("outside-schema"),
        ),
        (
            "a partition in another schema",
            s("CREATE TABLE other.p PARTITION OF {schema}.t DEFAULT"),
            Refused("outside-schema"),
        ),
        (
            "a tablespace on a partition",
            s("CREATE TABLE {schema}.p PARTITION OF {schema}.t DEFAULT TABLESPACE x"),
            Refused("outside-schema"),
        ),
    ]);
}

#[test]
fn detaching_a_partition_concurrently_needs_the_concurrent_kind() {
    let sql = "ALTER TABLE {schema}.obs DETACH PARTITION {schema}.x CONCURRENTLY";
    let p = lint_for("notes", sql, SqlKind::Sql).unwrap_err();
    assert!(p.iter().any(|x| x.rule == "concurrently"), "{p:?}");
    assert!(lint_for("notes", sql, SqlKind::SqlConcurrent).is_ok());
}

// ---- stored generated columns -----------------------------------------------------------------

#[test]
fn stored_generated_columns_pass_and_are_priced_as_the_rewrite_they_are() {
    // A generated column is a column definition with an expression. The lint reads the
    // expression's names like any others (a function must be the module's own or the server's
    // non-catalogue name), and the cost classifier prices adding one to an existing table as a
    // rewrite, so the plan asks for a window on a big table.
    check(&[
        (
            "in CREATE TABLE",
            s(
                "CREATE TABLE {schema}.t (a int, b int GENERATED ALWAYS AS (a * 2) STORED, c text GENERATED ALWAYS AS (lower(btrim(coalesce(a::text, '')))) STORED)",
            ),
            Pass,
        ),
        (
            "a call of the module's own immutable function",
            s(
                "CREATE TABLE {schema}.t (a text, k text GENERATED ALWAYS AS ({schema}.norm(a)) STORED)",
            ),
            Pass,
        ),
        (
            "an identity column",
            s("CREATE TABLE {schema}.t (id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY)"),
            Pass,
        ),
        (
            "ADD COLUMN",
            s("ALTER TABLE {schema}.t ADD COLUMN c int GENERATED ALWAYS AS (a + 1) STORED"),
            Pass,
        ),
        (
            "a generated column that names a catalogue function is the catalogue's",
            s(
                "CREATE TABLE {schema}.t (a int, b text GENERATED ALWAYS AS (pg_read_file('x')) STORED)",
            ),
            Refused("outside-schema"),
        ),
    ]);
    let s = lint_for(
        "notes",
        "ALTER TABLE {schema}.t ADD COLUMN c int GENERATED ALWAYS AS (a + 1) STORED",
        SqlKind::Sql,
    )
    .unwrap();
    assert_eq!(s[0].class, crate::ddl::Class::Rewrite);
}

// ---- GET DIAGNOSTICS --------------------------------------------------------------------------

#[test]
fn get_diagnostics_passes_and_its_pg_items_are_not_catalogue_names() {
    // `GET DIAGNOSTICS` is a PL/pgSQL statement inside a body, which the lint reads as SQL
    // again. A bare word that starts with `pg_` is refused anywhere else, because the server
    // finds the catalogue's tables and functions without a schema in front (`pg_authid`,
    // `pg_sleep`); the six items of GET DIAGNOSTICS that start with `pg_` are not those, and
    // are accepted in the place of an item (after the `=` of a GET DIAGNOSTICS statement) and
    // nowhere else.
    check(&[
        ("ROW_COUNT", body("GET DIAGNOSTICS n = ROW_COUNT;"), Pass),
        (
            "CURRENT",
            body("GET CURRENT DIAGNOSTICS n = ROW_COUNT;"),
            Pass,
        ),
        ("PG_CONTEXT", body("GET DIAGNOSTICS c = PG_CONTEXT;"), Pass),
        (
            "PG_ROUTINE_OID",
            body("GET DIAGNOSTICS o = PG_ROUTINE_OID;"),
            Pass,
        ),
        (
            "STACKED, the error items",
            body(
                "GET STACKED DIAGNOSTICS m = MESSAGE_TEXT, s = RETURNED_SQLSTATE, c = PG_EXCEPTION_CONTEXT, d = PG_EXCEPTION_DETAIL, h = PG_EXCEPTION_HINT, t = PG_DATATYPE_NAME;",
            ),
            Pass,
        ),
        (
            "in an exception block, with :=",
            body(
                "BEGIN PERFORM 1; EXCEPTION WHEN OTHERS THEN GET STACKED DIAGNOSTICS c := PG_EXCEPTION_CONTEXT; END;",
            ),
            Pass,
        ),
        (
            "after an UPDATE",
            body(
                "UPDATE {schema}.t SET a = 1; GET DIAGNOSTICS n = ROW_COUNT; IF n = 0 THEN RAISE EXCEPTION 'none'; END IF;",
            ),
            Pass,
        ),
        // Not an item: still the catalogue's.
        (
            "pg_authid after an equals sign",
            body("x = pg_authid;"),
            Refused("outside-schema"),
        ),
        (
            "pg_context in an ordinary assignment",
            body("c := pg_context;"),
            Refused("outside-schema"),
        ),
        (
            "pg_sleep in GET DIAGNOSTICS",
            body("GET DIAGNOSTICS n = pg_sleep;"),
            Refused("outside-schema"),
        ),
        (
            "a variable called like a catalogue name",
            body("GET DIAGNOSTICS pg_n = ROW_COUNT;"),
            Refused("outside-schema"),
        ),
        (
            "an item after the statement has ended",
            body("GET DIAGNOSTICS n = ROW_COUNT; x = pg_context;"),
            Refused("outside-schema"),
        ),
    ]);
}

// ---- SET in a function ------------------------------------------------------------------------

#[test]
fn a_function_may_say_set_timezone_and_the_other_built_in_settings_but_not_the_ones_that_hand_out_rights()
 {
    // A `SET` clause in the header of a function and a `SET LOCAL` in its body last as long as
    // the function (the clause) or the transaction (the statement) and give no right to
    // anything: a time zone, a date style, a timeout. The step's own session is set by the
    // runner (Decision 5), so a step does not need to `SET` anything at its top level, and a
    // top-level SET is refused as it was.
    check(&[
        (
            "header, timezone",
            header("SET timezone = 'Europe/Stockholm'"),
            Pass,
        ),
        (
            "header, TO and TIME ZONE",
            header("SET TIME ZONE 'UTC'"),
            Pass,
        ),
        (
            "header, FROM CURRENT",
            header("SET datestyle FROM CURRENT"),
            Pass,
        ),
        (
            "header, two settings",
            header("SET timezone = 'UTC' SET extra_float_digits = 3"),
            Pass,
        ),
        (
            "body, SET LOCAL timezone",
            body("SET LOCAL timezone = 'UTC';"),
            Pass,
        ),
        (
            "body, SET LOCAL timeout",
            body("SET LOCAL statement_timeout = '5s';"),
            Pass,
        ),
        // Refused.
        (
            "header, role",
            header("SET role = 'postgres'"),
            Refused("role-change"),
        ),
        (
            "header, session_authorization",
            header("SET session_authorization = 'postgres'"),
            Refused("role-change"),
        ),
        (
            "header, session_replication_role",
            header("SET session_replication_role = replica"),
            Refused("setting"),
        ),
        (
            "header, even the module's own setting (set_config says whose it is)",
            header("SET mod_notes.mode = 'x'"),
            Refused("setting"),
        ),
        (
            "body, even the module's own setting",
            body("SET LOCAL mod_notes.mode = 'x';"),
            Refused("setting"),
        ),
        (
            "header, a setting of obop",
            header("SET obop.ctx = 'x'"),
            Refused("setting"),
        ),
        (
            "header, another module's setting",
            header("SET mod_other.mode = 'x'"),
            Refused("setting"),
        ),
        (
            "body, session_replication_role",
            body("SET LOCAL session_replication_role = replica;"),
            Refused("setting"),
        ),
        (
            "body, a setting of obop",
            body("SET LOCAL obop.history_maint = 'on';"),
            Refused("setting"),
        ),
        (
            "body, another module's setting",
            body("SET mod_other.mode = 'x';"),
            Refused("setting"),
        ),
        (
            "body, role",
            body("SET LOCAL ROLE postgres;"),
            Refused("role-change"),
        ),
        (
            "body, search_path",
            body("SET search_path = public;"),
            Refused("search-path"),
        ),
        (
            "body, SET LOCAL search_path",
            body("SET LOCAL search_path = public;"),
            Refused("search-path"),
        ),
        (
            "body, SET LOCAL with a quoted search_path",
            body(r#"SET LOCAL "search_path" = public;"#),
            Refused("search-path"),
        ),
        // A quoted name is the same setting: the server folds the case of the name inside the
        // quotes, so `"role"` switches role as `role` does.
        (
            "body, a quoted role",
            body(r#"SET LOCAL "role" = 'victim';"#),
            Refused("role-change"),
        ),
        (
            "body, a quoted role in capitals",
            body(r#"SET "ROLE" = 'victim';"#),
            Refused("role-change"),
        ),
        (
            "body, a quoted session_authorization",
            body(r#"SET "session_authorization" = 'x';"#),
            Refused("role-change"),
        ),
        (
            "body, RESET of a quoted role",
            body(r#"RESET "role";"#),
            Refused("role-change"),
        ),
        (
            "header, a quoted role",
            header(r#"SET "role" = 'victim'"#),
            Refused("role-change"),
        ),
        // A plain SET (or SET SESSION) in a body lasts as long as the connection: the next
        // caller of a pooled connection would start with it. The header clause ends with the
        // function and SET LOCAL ends with the transaction.
        (
            "body, plain SET timezone",
            body("SET timezone = 'Asia/Tokyo';"),
            Refused("setting"),
        ),
        (
            "body, SET SESSION timeout",
            body("SET SESSION statement_timeout = 0;"),
            Refused("setting"),
        ),
        (
            "body, plain SET of row_security",
            body("SET row_security = off;"),
            Refused("setting"),
        ),
        (
            "body, SET LOCAL TIME ZONE",
            body("SET LOCAL TIME ZONE 'UTC';"),
            Pass,
        ),
        (
            "a second search_path in the header",
            header("SET search_path = public"),
            Refused("search-path"),
        ),
        (
            "top level, timezone",
            s("SET timezone = 'UTC' -- {schema}"),
            Refused("role-change"),
        ),
        // A column called set-something is a column.
        (
            "a column called role in an UPDATE of a body",
            body("UPDATE {schema}.t SET role = 'x';"),
            Pass,
        ),
    ]);
}
