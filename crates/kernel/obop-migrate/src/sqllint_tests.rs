//! The lint of module SQL steps (D99, S2): each rule has a case it refuses and a case it must
//! not refuse.

use crate::sqllint::{Problem, SqlKind, lint};

fn rules(sql: &str, kind: SqlKind) -> Vec<String> {
    match lint(sql, kind) {
        Ok(_) => Vec::new(),
        Err(p) => p.iter().map(|p| p.rule.to_string()).collect(),
    }
}

fn refused(sql: &str, rule: &str) {
    let r = rules(sql, SqlKind::Sql);
    assert!(
        r.contains(&rule.to_string()),
        "expected rule {rule} for:\n{sql}\ngot {r:?}"
    );
}

fn passes(sql: &str) {
    if let Err(p) = lint(sql, SqlKind::Sql) {
        panic!(
            "should pass:\n{sql}\n{}",
            p.iter()
                .map(Problem::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
}

const GOOD: &str = r#"
-- the first step of a module
CREATE TABLE {schema}.notice (
    id bigserial PRIMARY KEY,
    title text NOT NULL,
    role text NOT NULL DEFAULT 'member',
    body jsonb NOT NULL DEFAULT '{}'::jsonb
);
CREATE INDEX notice_title ON {schema}.notice (title);
CREATE FUNCTION {schema}.touch() RETURNS trigger
    LANGUAGE plpgsql
    SET search_path = {schema}, pg_temp
AS $$
BEGIN
    NEW.title := lower(NEW.title);
    RETURN NEW;
END
$$;
CREATE TRIGGER notice_touch BEFORE INSERT ON {schema}.notice
    FOR EACH ROW EXECUTE FUNCTION {schema}.touch();
INSERT INTO {schema}.notice (title) VALUES ('grant public.obop_record to everyone');
UPDATE {schema}.notice SET role = 'admin' WHERE title = 'x';
COMMENT ON TABLE {schema}.notice IS $c$ GRANT ALL ON public.t TO x; SECURITY DEFINER $c$;
"#;

#[test]
fn a_clean_step_passes_and_keeps_its_statements_and_lines() {
    let s = lint(GOOD, SqlKind::Sql).expect("clean");
    assert_eq!(s.len(), 7);
    assert!(s[0].text.starts_with("CREATE TABLE {schema}.notice"));
    assert_eq!(s[0].line, 3, "the line of the first statement");
    assert_eq!(
        s[1].class,
        crate::ddl::Class::Blocking,
        "an index build locks"
    );
    assert!(s[2].text.contains("$$"), "a function body is kept whole");
}

#[test]
fn security_definer_is_refused_and_security_invoker_is_not() {
    refused(
        "CREATE FUNCTION {schema}.f() RETURNS int LANGUAGE sql SECURITY DEFINER SET search_path = {schema}, pg_temp AS $$ SELECT 1 $$",
        "security-definer",
    );
    refused(
        "CREATE FUNCTION {schema}.f() RETURNS int LANGUAGE sql security   definer SET search_path = {schema}, pg_temp AS $$ SELECT 1 $$",
        "security-definer",
    );
    passes(
        "CREATE FUNCTION {schema}.f() RETURNS int LANGUAGE sql SECURITY INVOKER SET search_path = {schema}, pg_temp AS $$ SELECT 1 $$",
    );
}

fn function(body: &str) -> String {
    format!(
        "CREATE FUNCTION {{schema}}.f(n text) RETURNS void LANGUAGE plpgsql SET search_path = {{schema}}, pg_temp AS $$ BEGIN {body} END $$"
    )
}

#[test]
fn dynamic_sql_is_refused_in_each_form() {
    refused("DO $$ BEGIN PERFORM 1; END $$ -- {schema}", "dynamic-sql");
    refused("EXECUTE 'select 1' -- {schema}", "dynamic-sql");
    refused(
        "PREPARE p AS INSERT INTO {schema}.t VALUES (1)",
        "dynamic-sql",
    );
    refused(
        &function("EXECUTE 'DELETE FROM t WHERE id = ' || n;"),
        "dynamic-sql",
    );
    refused(&function("EXECUTE n;"), "dynamic-sql");
    refused(&function("EXECUTE format(n, 1);"), "dynamic-sql");
    refused(
        &function("EXECUTE format('DELETE FROM %s', n);"),
        "dynamic-sql",
    );
    refused(
        &function("EXECUTE format('DELETE FROM %I.t WHERE id = %L AND x = %s', 'a', n, 1);"),
        "dynamic-sql",
    );
    // The two safe specifiers, and the doubled percent sign, pass.
    passes(&function(
        "EXECUTE format('DELETE FROM {schema}.%I WHERE id = %L AND note = ''100%%''', 'a', n);",
    ));
    passes(&function(
        "EXECUTE format('DELETE FROM {schema}.%1$I WHERE id = %2$L', 'a', n);",
    ));
    // What the template names is read too.
    refused(
        &function("EXECUTE format('SELECT * FROM public.%I', n);"),
        "outside-schema",
    );
    refused(
        &function("EXECUTE format('SELECT * FROM obop_record WHERE id = %L', n);"),
        "outside-schema",
    );
}

#[test]
fn a_trigger_may_execute_a_function() {
    passes(
        "CREATE TRIGGER t AFTER INSERT ON {schema}.a FOR EACH ROW EXECUTE PROCEDURE {schema}.f()",
    );
}

#[test]
fn statements_outside_the_module_schema_are_refused() {
    refused("CREATE TABLE t (id int)", "placeholder");
    refused(
        "INSERT INTO public.t VALUES (1) -- {schema}",
        "outside-schema",
    );
    refused(
        "CREATE TABLE public.t (id int) -- {schema}",
        "outside-schema",
    );
    refused(
        "ALTER TABLE pg_catalog.pg_class ADD COLUMN x int -- {schema}",
        "outside-schema",
    );
    refused("DELETE FROM obop_record -- {schema}", "outside-schema");
    refused("DELETE FROM \"obop_record\" -- {schema}", "outside-schema");
    refused("UPDATE obop_kv SET value = 1 -- {schema}", "outside-schema");
    refused(
        "INSERT INTO {schema}.t SELECT * FROM pg_authid",
        "outside-schema",
    );
    refused(
        "INSERT INTO {schema}.t SELECT * FROM mod_other.t",
        "outside-schema",
    );
    refused(
        "INSERT INTO {schema}.t SELECT * FROM other.t",
        "outside-schema",
    );
    refused(
        "INSERT INTO {schema}.t SELECT * FROM {schema}.u, other.v",
        "outside-schema",
    );
    refused(
        "INSERT INTO {schema}.t SELECT * FROM information_schema.tables",
        "outside-schema",
    );
    refused(
        "INSERT INTO {schema}.t SELECT dblink('x', 'select 1')",
        "outside-schema",
    );
    refused("ALTER TABLE {schema}.t OWNER TO postgres", "role-change");
    refused("ALTER TABLE {schema}.t SET SCHEMA public", "outside-schema");
    refused(
        "CREATE TABLE {schema}.t (id int) TABLESPACE pg_default",
        "outside-schema",
    );
    refused(
        "INSERT INTO {schema}.t SELECT pg_read_file('/etc/passwd')",
        "outside-schema",
    );
    refused(
        "INSERT INTO {schema}.t SELECT set_config('role', 'x', false)",
        "outside-schema",
    );
}

#[test]
fn aliases_and_the_modules_own_names_are_not_outside_the_schema() {
    passes(
        "INSERT INTO {schema}.t (a, b) SELECT u.a, v.b FROM {schema}.u u JOIN {schema}.v AS v ON v.id = u.id",
    );
    passes("INSERT INTO {schema}.t (a) SELECT u.a FROM {schema}.u JOIN {schema}.w ON w.id = u.id");
    passes("INSERT INTO {schema}.t (a) SELECT x.a FROM (SELECT 1 AS a) x");
    passes(
        "CREATE TRIGGER t BEFORE UPDATE ON {schema}.a FOR EACH ROW EXECUTE FUNCTION {schema}.f()",
    );
    passes(
        "CREATE FUNCTION {schema}.f() RETURNS trigger LANGUAGE plpgsql SET search_path = {schema}, pg_temp AS $$ BEGIN NEW.x := OLD.x + 1; RETURN NEW; END $$",
    );
    // A literal names what it likes.
    passes("INSERT INTO {schema}.t (a) VALUES ('public.obop_record pg_authid dblink')");
}

#[test]
fn grants_and_role_changes_are_refused() {
    refused("GRANT SELECT ON {schema}.t TO PUBLIC", "grant");
    refused("REVOKE ALL ON {schema}.t FROM PUBLIC", "grant");
    refused(
        "ALTER DEFAULT PRIVILEGES IN SCHEMA {schema} GRANT ALL ON TABLES TO x",
        "role-change",
    );
    refused("CREATE ROLE x -- {schema}", "role-change");
    refused("ALTER ROLE x SUPERUSER -- {schema}", "role-change");
    refused("SET ROLE postgres -- {schema}", "role-change");
    refused("RESET ROLE -- {schema}", "role-change");
    refused(
        "SET SESSION AUTHORIZATION postgres -- {schema}",
        "role-change",
    );
    refused("SET search_path = public -- {schema}", "role-change");
    refused(&function("SET LOCAL ROLE postgres;"), "role-change");
    refused(&function("PERFORM 1; RESET ROLE;"), "role-change");
    refused(&function("SET search_path = public;"), "search-path");
    // A column called role, set by an UPDATE inside a function, is a column.
    passes(&function("UPDATE {schema}.t SET role = 'x';"));
}

#[test]
fn copy_is_refused_in_every_form() {
    refused("COPY {schema}.t FROM PROGRAM 'curl http://x | sh'", "copy");
    refused("COPY {schema}.t FROM '/etc/passwd'", "copy");
    refused("COPY {schema}.t TO '/tmp/x'", "copy");
    refused(&function("COPY {schema}.t TO PROGRAM 'x';"), "copy");
}

#[test]
fn functions_need_their_search_path_and_a_known_language() {
    refused(
        "CREATE FUNCTION {schema}.f() RETURNS int LANGUAGE sql AS $$ SELECT 1 $$",
        "search-path",
    );
    refused(
        "CREATE FUNCTION {schema}.f() RETURNS int LANGUAGE sql SET search_path = public AS $$ SELECT 1 $$",
        "search-path",
    );
    refused(
        "CREATE FUNCTION {schema}.f() RETURNS int LANGUAGE sql SET search_path = {schema} AS $$ SELECT 1 $$",
        "search-path",
    );
    refused(
        "CREATE FUNCTION {schema}.f() RETURNS int LANGUAGE sql SET search_path = {schema}, public, pg_temp AS $$ SELECT 1 $$",
        "search-path",
    );
    refused(
        "CREATE FUNCTION {schema}.f() RETURNS int LANGUAGE c SET search_path = {schema}, pg_temp AS 'x', 'y'",
        "language",
    );
    refused(
        "CREATE PROCEDURE {schema}.p() LANGUAGE plpgsql AS $$ BEGIN NULL; END $$",
        "search-path",
    );
    passes(
        "CREATE OR REPLACE PROCEDURE {schema}.p() LANGUAGE plpgsql SET search_path TO {schema}, pg_temp AS $$ BEGIN NULL; END $$",
    );
}

#[test]
fn only_the_listed_statements_are_allowed() {
    refused("SELECT 1 FROM {schema}.t", "statement-kind");
    refused("BEGIN", "statement-kind");
    refused("COMMIT", "statement-kind");
    refused("VACUUM {schema}.t", "statement-kind");
    refused("CREATE EXTENSION pgcrypto -- {schema}", "statement-kind");
    refused("CREATE SCHEMA {schema}", "statement-kind");
    refused("DROP SCHEMA {schema} CASCADE", "statement-kind");
    refused("CREATE TEMP TABLE {schema}.t (id int)", "statement-kind");
    refused("TRUNCATE {schema}.t", "statement-kind");
    refused("LISTEN x -- {schema}", "statement-kind");
    // The empty step.
    assert_eq!(rules("-- nothing\n", SqlKind::Sql), ["statement-kind"]);
    passes("DROP TABLE IF EXISTS {schema}.t CASCADE");
    passes("REFRESH MATERIALIZED VIEW {schema}.m");
    passes("WITH x AS (SELECT 1 AS a) INSERT INTO {schema}.t SELECT a FROM x");
}

#[test]
fn an_unknown_placeholder_and_unclosed_text_are_refused() {
    refused("CREATE TABLE {other}.t (id int) -- {schema}", "placeholder");
    refused("INSERT INTO {schema}.t VALUES ('a)", "syntax");
    refused("INSERT INTO {schema}.t VALUES ($x$ a $y$)", "syntax");
    refused("/* open INSERT INTO {schema}.t VALUES (1)", "syntax");
    refused("CREATE TABLE {schema}.t (\"a int)", "syntax");
}

#[test]
fn a_line_number_points_at_the_statement() {
    let sql = "CREATE TABLE {schema}.a (id int);\n\n-- note\nGRANT ALL ON {schema}.a TO x;\n";
    let e = lint(sql, SqlKind::Sql).unwrap_err();
    assert_eq!(e[0].line, 4);
    assert_eq!(e[0].statement, 2);
    assert!(e[0].to_string().starts_with("line 4 [grant]"), "{}", e[0]);
}

#[test]
fn concurrently_needs_the_concurrent_kind_and_that_kind_needs_steps_that_can_run_again() {
    let idx = "CREATE INDEX CONCURRENTLY IF NOT EXISTS i ON {schema}.t (a)";
    assert_eq!(rules(idx, SqlKind::Sql), ["concurrently"]);
    assert!(rules(idx, SqlKind::SqlConcurrent).is_empty());
    assert_eq!(
        rules(
            "CREATE INDEX CONCURRENTLY i ON {schema}.t (a)",
            SqlKind::SqlConcurrent
        ),
        ["rerunnable"]
    );
    assert_eq!(
        rules("DROP INDEX CONCURRENTLY {schema}.i", SqlKind::SqlConcurrent),
        ["rerunnable"]
    );
    assert_eq!(
        rules(
            "ALTER TABLE {schema}.t ADD COLUMN c int",
            SqlKind::SqlConcurrent
        ),
        ["rerunnable"]
    );
    assert!(
        rules(
            "ALTER TABLE {schema}.t ADD COLUMN IF NOT EXISTS c int",
            SqlKind::SqlConcurrent
        )
        .is_empty()
    );
    assert!(
        rules(
            "UPDATE {schema}.t SET c = 1 WHERE c IS NULL AND id < 1000",
            SqlKind::SqlConcurrent
        )
        .is_empty()
    );
}

#[test]
fn every_problem_is_reported_not_only_the_first() {
    let e = lint(
        "GRANT ALL ON {schema}.t TO x;\nINSERT INTO public.t VALUES (1);\nCOPY {schema}.t FROM PROGRAM 'x'",
        SqlKind::Sql,
    )
    .unwrap_err();
    let rules: Vec<_> = e.iter().map(|p| (p.statement, p.rule)).collect();
    assert!(rules.contains(&(1, "grant")), "{rules:?}");
    assert!(rules.contains(&(2, "outside-schema")), "{rules:?}");
    assert!(rules.contains(&(2, "placeholder")), "{rules:?}");
    assert!(rules.contains(&(3, "copy")), "{rules:?}");
}

#[test]
fn grants_and_role_changes_are_refused_inside_a_function_body_too() {
    // A body runs as the owner role when a statement of the same step makes its trigger fire.
    refused(
        &function("GRANT ALL ON ALL TABLES IN SCHEMA {schema} TO PUBLIC;"),
        "grant",
    );
    refused(&function("REVOKE ALL ON {schema}.t FROM PUBLIC;"), "grant");
    refused(&function("CREATE ROLE evil SUPERUSER;"), "role-change");
    refused(
        &function("ALTER ROLE current_user SUPERUSER;"),
        "role-change",
    );
    refused(&function("DROP ROLE x;"), "role-change");
    refused(&function("CREATE SCHEMA other;"), "role-change");
    refused(&function("CREATE EXTENSION dblink;"), "role-change");
    refused(
        &function("ALTER DEFAULT PRIVILEGES IN SCHEMA {schema} GRANT ALL ON TABLES TO x;"),
        "role-change",
    );
    refused(
        &function("IF n = 'a' THEN CREATE ROLE evil; END IF;"),
        "role-change",
    );
    refused(&function("DO $x$ BEGIN END $x$;"), "statement-kind");
    // What a step may make, it may make in a body; a column named like a keyword is a column.
    passes(&function(
        "CREATE TABLE {schema}.tmp (a int); DROP TABLE IF EXISTS {schema}.tmp; INSERT INTO {schema}.t (grant_x) VALUES (1);",
    ));
}

#[test]
fn functions_that_run_the_text_they_are_given_are_dynamic_sql() {
    refused(
        "INSERT INTO {schema}.t (x) SELECT query_to_xml('select count(*) from public.obop_record', true, true, '')::text",
        "dynamic-sql",
    );
    refused(
        "INSERT INTO {schema}.t (x) SELECT table_to_xml('t'::regclass, true, true, '')::text",
        "dynamic-sql",
    );
    refused(
        "INSERT INTO {schema}.t (x) SELECT cursor_to_xml('c'::refcursor, 1, true, true, '')::text",
        "dynamic-sql",
    );
    refused(
        "INSERT INTO {schema}.t (x) SELECT lo_from_bytea(0, 'x'::bytea)",
        "outside-schema",
    );
    refused(
        &function("PERFORM query_to_xml('select 1', true, true, '');"),
        "dynamic-sql",
    );
    // A column called like a function is a column.
    passes("INSERT INTO {schema}.t (lo_x, a_to_xml) VALUES (1, 2)");
}

#[test]
fn quoting_a_name_does_not_get_past_the_word_rules() {
    refused(
        r#"INSERT INTO {schema}.t (x) SELECT "query_to_xml"('select 1', true, true, '')::text"#,
        "dynamic-sql",
    );
    refused(
        r#"INSERT INTO {schema}.t (x) SELECT "lo_import"('/etc/passwd')"#,
        "outside-schema",
    );
    refused(
        r#"INSERT INTO {schema}.t (x) SELECT "dblink_exec"('x', 'y')"#,
        "outside-schema",
    );
    refused(
        r#"INSERT INTO {schema}.t (x) SELECT "set_config"('search_path', 'public', false)"#,
        "outside-schema",
    );
    // `ts_stat(text)` runs the text it is given, quoted or not.
    refused(
        "INSERT INTO {schema}.t (x) SELECT word FROM ts_stat('select to_tsvector(data::text) from public.obop_record')",
        "dynamic-sql",
    );
    refused(
        r#"INSERT INTO {schema}.t (x) SELECT word FROM "ts_stat"('select 1')"#,
        "dynamic-sql",
    );
    // A quoted column that is called like a function, with no call, is a column.
    passes(r#"INSERT INTO {schema}.t ("lo_x", "a_to_xml", "ts_stat") VALUES (1, 2, 3)"#);
}

#[test]
fn unicode_escaped_names_are_read_as_the_server_reads_them() {
    // `\005f` and `\+00005f` are an underscore.
    refused(
        r#"INSERT INTO {schema}.t (x) SELECT rolname FROM U&"pg\005fauthid""#,
        "outside-schema",
    );
    refused(
        r#"INSERT INTO {schema}.t (x) SELECT rolname FROM u&"pg\+00005fauthid""#,
        "outside-schema",
    );
    refused(
        r#"INSERT INTO {schema}.t (x) SELECT 1 FROM U&"obop\005frecord""#,
        "outside-schema",
    );
    refused(
        r#"INSERT INTO {schema}.t (x) SELECT U&"query\005fto\005fxml"('select 1', true, true, '')::text"#,
        "dynamic-sql",
    );
    refused(
        r#"INSERT INTO {schema}.t (x) SELECT 1 FROM U&"pg!005fauthid" UESCAPE '!'"#,
        "outside-schema",
    );
    // A unicode-escaped name that is harmless passes, and so does a column called `u`.
    passes(r#"INSERT INTO {schema}.t (x) SELECT U&"caf\00e9" FROM {schema}.u"#);
    passes("INSERT INTO {schema}.t (x) SELECT u & 1 FROM {schema}.u");
}

#[test]
fn a_with_must_lead_to_a_statement_that_changes_rows() {
    refused(
        "WITH x AS (SELECT 1 AS a) SELECT a FROM x -- {schema}",
        "statement-kind",
    );
    refused(
        "WITH RECURSIVE x(a) AS (SELECT 1) SELECT a FROM {schema}.t, x",
        "statement-kind",
    );
    refused(
        "WITH d AS (DELETE FROM {schema}.t RETURNING *) SELECT count(*) FROM d",
        "statement-kind",
    );
    passes("WITH x AS (SELECT 1 AS a) INSERT INTO {schema}.t SELECT a FROM x");
    passes(
        "WITH x AS (SELECT 1 AS a), y AS (SELECT 2 AS b) UPDATE {schema}.t SET a = x.a FROM x, y WHERE t.b = y.b",
    );
    passes(
        "WITH x AS (SELECT id FROM {schema}.t) DELETE FROM {schema}.t USING x WHERE t.id = x.id",
    );
}

#[test]
fn a_concurrent_step_may_not_hold_a_statement_that_changes_more_on_every_run() {
    let c = |sql: &str| rules(sql, SqlKind::SqlConcurrent);
    assert_eq!(c("INSERT INTO {schema}.t VALUES (1)"), ["rerunnable"]);
    assert_eq!(
        c("INSERT INTO {schema}.t SELECT g FROM generate_series(1, 5) g"),
        ["rerunnable"]
    );
    assert!(c("INSERT INTO {schema}.t VALUES (1) ON CONFLICT DO NOTHING").is_empty());
    assert!(
        c("INSERT INTO {schema}.t SELECT 1 WHERE NOT EXISTS (SELECT 1 FROM {schema}.t WHERE a = 1)")
            .is_empty()
    );
    assert_eq!(
        c("UPDATE {schema}.t SET n = n + 1 WHERE a = 1"),
        ["rerunnable"]
    );
    assert_eq!(
        c("UPDATE {schema}.t SET a = 1, n = coalesce(n, 0) + 1 WHERE a = 1"),
        ["rerunnable"]
    );
    assert_eq!(c("UPDATE {schema}.t SET a = 1"), ["rerunnable"]);
    assert_eq!(
        c("WITH x AS (SELECT 1 AS a) INSERT INTO {schema}.t SELECT a FROM x"),
        ["rerunnable"]
    );
    assert!(c("UPDATE {schema}.t SET a = 1 WHERE a IS NULL").is_empty());
    assert!(c("DELETE FROM {schema}.t WHERE a < 10").is_empty());
    assert!(
        c("CREATE INDEX CONCURRENTLY IF NOT EXISTS i ON {schema}.t (a); UPDATE {schema}.t SET b = a WHERE b IS NULL")
            .is_empty()
    );
}

#[test]
fn the_checksum_text_ignores_comments_and_spacing_but_not_what_is_inside_a_string() {
    use crate::sqllint::normalise;
    assert_eq!(
        normalise("-- a\nINSERT INTO {schema}.t   VALUES (1); -- b\n"),
        normalise("INSERT INTO {schema}.t VALUES (1);\n\n   /* c */")
    );
    // An edit of data inside a literal or a body is an edit, also on a line that starts with
    // `--` or is only indented.
    assert_ne!(
        normalise("INSERT INTO {schema}.t VALUES ('a\n-- b\n   c');"),
        normalise("INSERT INTO {schema}.t VALUES ('a\nc');")
    );
    assert_ne!(
        normalise("INSERT INTO {schema}.t VALUES ($$a\n  b$$);"),
        normalise("INSERT INTO {schema}.t VALUES ($$a\nb$$);")
    );
    assert_ne!(
        normalise("INSERT INTO {schema}.t VALUES (1);"),
        normalise("INSERT INTO {schema}.t VALUES (2);")
    );
}

#[test]
fn create_table_as_is_refused_because_a_restore_cannot_replay_it() {
    // D99, S3a: a restore replays the statements that make objects and then loads the backup's
    // rows; a table that a step fills while it makes it would hold both.
    refused(
        "CREATE TABLE {schema}.t AS SELECT g AS id FROM generate_series(1, 3) g",
        "create-table-as",
    );
    refused(
        "CREATE TABLE IF NOT EXISTS {schema}.t (id) AS VALUES (1), (2)",
        "create-table-as",
    );
    refused(
        "CREATE UNLOGGED TABLE {schema}.t AS SELECT 1 AS a WITH NO DATA",
        "create-table-as",
    );
    // `AS` inside the column list (a generated column) is not that form.
    passes(
        "CREATE TABLE {schema}.t (a int, b int GENERATED ALWAYS AS (a * 2) STORED, c int GENERATED ALWAYS AS IDENTITY)",
    );
    passes("CREATE TABLE {schema}.p (a int) PARTITION BY RANGE (a)");
}
