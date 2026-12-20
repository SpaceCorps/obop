//! The `obop` command as a library (D98): the start-up, the command line and the linked modules
//! of the `obop` binary, so that another Rust crate can build a server from them. The binary
//! (`src/main.rs`) is one call, `run(Build::stock())`. `app` is the composition root.
//!
//! A customer's binary does the same with its own modules:
//! `obop::run(obop::Build::stock().module(MyModule))`, where `MyModule` implements
//! `obop_native::NativeModule`. The public surface is `run`, `Build`, `BuildError`,
//! `ModuleSqlConfig` (the settings of [`Build::module_sql`]) and `app::App`, and with the `testkit`
//! feature (off in every release build) `testkit`, the test kit of a customer build (D98 C4). The
//! native module API itself (the trait, `Ctx` and `NATIVE_API_VERSION`) is in the crate
//! `obop-native`, and the version number counts the breaking changes of both.
//! `docs/CUSTOMER-BUILDS.md` is the guide for the author of a customer crate.

#[cfg(test)]
mod account_tests;
mod accounts_cmd;
#[cfg(test)]
mod accounts_tests;
#[cfg(test)]
mod ai_tests;
pub mod app;
#[cfg(test)]
mod app_ids_tests;
#[cfg(test)]
mod appointments_capacity_tests;
#[cfg(test)]
mod assert_lang_tests;
mod backup_cli;
#[cfg(test)]
mod backup_gate_tests;
mod bank_matching;
#[cfg(test)]
mod bank_matching_tests;
#[cfg(test)]
mod binary_routes_tests;
#[cfg(test)]
mod blobs_tests;
mod brand_cmd;
#[cfg(test)]
mod brand_cmd_tests;
#[cfg(test)]
mod brand_commands_tests;
#[cfg(test)]
mod brand_docs_tests;
#[cfg(test)]
mod brand_enrol_tests;
#[cfg(test)]
mod brand_http_tests;
#[cfg(test)]
mod brand_row_tests;
mod build;
mod build_commit;
#[cfg(test)]
mod build_commit_tests;
mod bulk_cmd;
#[cfg(test)]
mod bulk_tests;
#[cfg(test)]
mod bulk_write_tests;
mod company_settings;
#[cfg(test)]
mod connectors_tests;
#[cfg(test)]
mod cors_tests;
#[cfg(test)]
mod document_routes_tests;
#[cfg(test)]
mod drive_admin_tests;
mod drive_source;
#[cfg(test)]
mod drive_tests;
mod erase_cmd;
#[cfg(test)]
mod error_seam_tests;
#[cfg(test)]
mod events_tests;
mod expense_policy;
#[cfg(test)]
mod expense_policy_tests;
#[cfg(test)]
mod finance_supply_tests;
#[cfg(test)]
mod health_tests;
mod import_cmd;
#[cfg(test)]
mod import_map_tests;
mod import_oas;
#[cfg(test)]
mod import_oas_tests;
mod import_timeline;
#[cfg(test)]
mod internal_tables_scan_tests;
mod invoice_credit;
#[cfg(test)]
mod invoice_credit_tests;
mod invoice_posting;
#[cfg(test)]
mod invoice_posting_tests;
mod jobs_host;
#[cfg(test)]
mod kinds_tests;
mod layout_cli;
#[cfg(test)]
mod limits_tests;
#[cfg(test)]
mod literal_headers_tests;
#[cfg(test)]
mod mcp_tests;
#[cfg(test)]
mod mfa_tests;
mod migrate_cli;
#[cfg(test)]
mod mileage_tests;
#[cfg(test)]
mod model_tests;
mod modules_describe;
#[cfg(test)]
mod modules_tests;
#[cfg(test)]
mod oauth_tests;
#[cfg(test)]
mod one_way_tests;
#[cfg(test)]
mod open_order_tests;
mod openapi_cmd;
#[cfg(test)]
mod openapi_tests;
mod ops;
#[cfg(test)]
mod passkey_tests;
#[cfg(test)]
mod passthrough_tests;
#[cfg(test)]
mod payments_tests;
#[cfg(test)]
mod people_collab_hints_tests;
#[cfg(test)]
mod plans_cli_tests;
#[cfg(test)]
mod plans_http_tests;
#[cfg(test)]
mod plans_mail_tests;
mod pos_cash;
#[cfg(test)]
mod pos_cash_tests;
#[cfg(test)]
mod public_site_tests;
#[cfg(test)]
mod read_only_tests;
#[cfg(test)]
mod recorded_tables_tests;
#[cfg(test)]
mod route_counters_tests;
#[cfg(test)]
mod route_shape_tests;
mod routes_cmd;
#[cfg(test)]
mod routes_tests;
#[cfg(test)]
mod service_tests;
#[cfg(test)]
mod settings_cmd_tests;
#[cfg(test)]
mod setup_tests;
#[cfg(test)]
mod shell_pin_tests;
#[cfg(test)]
mod shell_tests;
mod sie;
#[cfg(test)]
mod sie_tests;
#[cfg(test)]
mod sign_observer_tests;
#[cfg(test)]
mod sign_tests;
mod time_billing;
#[cfg(test)]
mod time_billing_tests;
mod vat;
#[cfg(test)]
mod vat_tests;
// The reader of the Rust source that the scans of obop-http use, compiled here too (it is a file of
// that crate's tests and uses nothing of it): the scan of the tables the program names needs the
// real `App`, which only this crate has. What this crate's scan does not use is left alone.
#[cfg(test)]
mod platform_hosted_tests;
#[cfg(test)]
#[allow(dead_code)]
#[path = "../../kernel/obop-http/src/src_scan.rs"]
mod src_scan;
#[cfg(test)]
mod sso_tests;
mod stock_count;
#[cfg(test)]
mod stock_count_tests;
mod storage_cli;
#[cfg(feature = "testkit")]
pub mod testkit;
mod update_cmd;
#[cfg(test)]
mod update_move_tests;
#[cfg(test)]
mod update_tests;
mod upload_cmd;
#[cfg(test)]
mod upload_cmd_tests;
#[cfg(test)]
mod venue_bookings_tests;

use app::{App, DevAuth};
pub use build::{Build, BuildError};
use obop_auth::Auth;
use obop_commands::{Authenticator, Principal, Surface, Value, Vault, errors, names};
/// The settings that [`Build::module_sql`] takes (D99), so that a customer's binary needs no
/// internal crate to give them in code.
pub use obop_storage::modsql::ModuleSqlConfig;
use std::io::BufRead;
use std::process::ExitCode;
use std::sync::Arc;

const USAGE: &str = "usage: obop <command>
  --version                                     the name, the core version and the commit the build was made from: obop 0.2.3 (abcdef012345)
  modules labels TARGET LANG                    a label template (every translatable text, English values) for a module, bundled package or FILE
  modules check [--complete] [--catalog] [FILE...]
                                                the install gate over linked modules, or over package files (no database):
                                                parser, gate, dependencies and ranges against the built-ins and the bundled
                                                catalogue, core requirement. --catalog also demands what the bundled catalogue and
                                                the marketplace require (a licence, requires_core); --complete demands every text
                                                translated in each language present
  modules describe [--json] [FILE...]           what package files (or every bundled package) declare: models, groups, fields (kind,
                                                options, ref target, data class, limits, computed, numbered) and governed states (no
                                                database; --json is versioned, schema_version 1)
  modules list                                  every module with version, licence, core requirement and source
  modules tree [ID]                             the dependency tree of a module (or of every installed package)
  modules plan FILE|ID                          what installing a file or marketplace package would do, without doing it
  modules install FILE | uninstall ID           manage packages in the database (operator tool); an install brings its dependencies
  modules updates                               installed packages with a newer version on offer, and whether each can update here
  modules update ID | update-all                update one package (or every one that can) to the version on offer, atomically,
                                                data migrations included; `modules plan ID` shows the changes first
  modules rollback ID                           put a package back to the version before its last update, when the data allows
  modules market                                list the marketplace; install with `modules install-from ID`
  modules sql provision [--dry-run]             module SQL (D99): with the owner role (--db URL) and the login role named by OBOP_DB_MODULE_ROLE,
                                                make the group role, schema and grants of every module of the build that declares
                                                SQL; --dry-run prints each module's declared session and database locale and the statements, and connects to nothing
  modules sql erase --list | --subject KEY [--dry-run]
                                                module SQL (D99): erase a person from the tables the modules declared as keyed by a person,
                                                every module in one transaction (a failure erases nothing); --dry-run counts what it would
                                                touch and changes nothing; --list prints the declarations and connects to nothing; counts go to
                                                the security log (module_erase), never the subject. Runs on the module pool (OBOP_MODULE_DATABASE_URL)
  sequences backfill [MODEL [FIELD]]            number the records that were created before their sequence field existed
  admin create USER [--groups a,b | --all-groups]
                                                create a user; the password is read from stdin
  admin users                                   list the accounts with groups, status, two-factor and sessions
  admin groups USER [--groups a,b]              show the groups of USER, or replace them (checked against the registered groups;
                                                the last administrator keeps platform.admin); written to the security log
  admin offboard USER [--note TEXT]             disable USER and end for good every session, agent token and connected app
                                                (enabling later does not bring them back)
  admin disable USER | enable USER              disable or enable an account (an offboarded account is enabled again the same way)
  admin import FILE.csv [--dry-run] [--out FILE]
                                                create many users from a CSV (columns name, groups); each gets a generated temporary
                                                password to change at the first sign-in, printed once or written to FILE (mode 0600).
                                                All rows are checked first; one bad row creates nothing. At most 1000 rows
  admin sso status | clear                      Sign in with Microsoft (D91): show the provider, the bindings and the break-glass
                                                administrators, or remove the configuration (bindings stay)
  admin sso configure --tenant GUID --client-id GUID [--secret-stdin] [--enabled|--disabled]
                                                set the one Microsoft Entra tenant; the client secret is read from stdin and sealed
                                                under OBOP_SECRET_KEY (needed the first time; a later call without one keeps it, and
                                                without --enabled or --disabled keeps the switch)
  admin sso bind USER OID | unbind USER         bind an existing account to a person's object id in the directory, or remove that
  admin sso only USER on|off                    make USER sign in with Microsoft only (needs a binding, one sign-in with the button
                                                after it, and two other administrators who keep a password
                                                and a second factor), or turn that off
  admin sso set auto_create|trust_idp_for_admins on|off
  admin sso set allowed_domains|default_groups LIST
                                                the open sign-in (D106): make an account at a person's first Microsoft sign-in
                                                (only for the allowed domains, never for guests), the groups every such account
                                                gets, and whether platform.admin from the grant list needs no obop second factor.
                                                A LIST is separated by commas or spaces; - is none. Off by default
  admin sso grants [list] | get EMAIL | add EMAIL GROUPS | remove EMAIL | apply
  admin sso grants import FILE.csv [--dry-run] | export [--out FILE]
                                                the grant list (D106): which groups the accounts of a sign-in address get. A change
                                                applies at once and at every sign-in; it only takes groups the list gave. Import
                                                replaces the list (columns email, groups; one bad row changes nothing)
  admin brand status                            the instance branding (name, slug, logo, a title and a message per language, and the
                                                title, logo address, accent and tab icon of the public shop): what is in force and
                                                where each value comes from, the titles and messages that are stored, and any
                                                stored field that fell back
  admin brand configure [--name N] [--slug S] [--title LANG=TEXT]... [--message LANG=TEXT]...
                        [--logo-file FILE.svg | --clear-logo] [--hide-product-docs on|off]
                        [--from FILE.toml] [--dry-run]
                                                set the fields given and keep the others (the first call needs --name); an empty text
                                                clears a field (--title sv=); --hide-product-docs on hides the Brand book and the Guide
                                                from the people of the instance; --from reads the [record] table of a values file;
                                                --dry-run checks and writes nothing; every change is written to the security log
  admin brand clear [--dry-run]                 remove the branding
  admin brand check FILE.svg                    say whether FILE.svg is an artwork the branding accepts and its version, or every
                                                reason it is refused (no database)
  admin reset-mfa USER --db URL                break-glass: remove USER's two-factor (app and passkeys) and sessions (needs database
                                                access; writes an audit record); see docs/DEPLOY.md
  agent-token USER --scopes a,b [--label TEXT]  issue a scoped agent token (shown once)
  service-key hash                              D102: read a key of an outside caller from stdin and print its hash, in the form
                                                `service_key.import` takes, so a key can move to a service account without anyone
                                                seeing it (no database; a key under 32 characters or with fewer than 12 different
                                                ones is refused). Service accounts and keys are the commands service_account.* and
                                                service_key.* (`obop call service_key issue account=NAME days=90`)
  routes status [ROUTE] [--caller WHO] [--json]
                                                D102 R5: every route of the build's module route trees with who answers it (the instance
                                                or an upstream service), its calls of the last 28 days by owner, a note when an open
                                                route has no limit per address or a route had no call in 28 days; --caller counts one
                                                caller (an account id, or unknown:XXXXXXXX as the counts show an unknown key). The
                                                same as `obop call route_owner status`; needs the group routes.operator
  routes openapi CONTRACT [--out FILE]          D102 R5: the OpenAPI 3.1 document of one contract (name@major) of the build's route trees,
                                                every route of it, written without a server and without a database; a server gives a
                                                caller the part whose group the caller holds, at /api/openapi-CONTRACT.json
  platform serve [--addr A] [--static DIR]      the control plane: sign up and get your own instance
      --provisioner local|sliplane|fake         (default local: child processes on this machine)
      --instance-static DIR                     backoffice build served by local instances
      sliplane needs SLIPLANE_ACCOUNT, OBOP_SLIPLANE_PROJECT, OBOP_SLIPLANE_SERVER, OBOP_CELL_ADMIN_URL
      and OBOP_IMAGE (preferred: a published image) or OBOP_REPO (+ OBOP_BRANCH: Sliplane builds each
      instance); optional OBOP_REGISTRY_CREDENTIAL (a private image), OBOP_MARKETPLACE_URL and
      OBOP_CELL_INSTANCE_HOST (host:port instances use for the cell, e.g. obop-postgres.internal:5432),
      OBOP_CELL_INSTANCE_HOST (host:port instances use for the cell, e.g. obop-postgres.internal:5432)
      the control plane also serves /community (forum) and /status (status page); settings:
      OBOP_PLATFORM_ADMINS (staff emails), OBOP_PUBLIC_URL, OBOP_STATUS_INTERVAL_SECS (default 60),
      OBOP_CELL_ADMIN_URL (adds the cell database check)
  status incident create --title T [--impact none|minor|major|critical] [--status S]
      [--components website,api,community,provisioning,celldb,instances] [--message M]
  status incident update ID [--status investigating|identified|monitoring|resolved]
      [--impact I] --message M
  status incident resolve ID [--message M] | status incident list
                                                manage status-page incidents (--db as for platform serve)
  serve [--addr 127.0.0.1:8080] [--static DIR]  REST API and the backoffice
      --roles http,scheduler,workers            what this process does (or OBOP_ROLES): http serves the API and the back office, scheduler
                                                fires schedules, workers runs queued jobs, jobs is both of those, all is every role;
                                                the default is http, as before (docs/DEPLOY.md, Background jobs)
      --public-site                             also serve the public website and shop at / (or OBOP_PUBLIC_SITE=1);
                                                the backoffice then moves to --admin-prefix (default /admin)
      --trust-proxy                             take the client address from X-Forwarded-For (OBOP_TRUST_PROXY=1)
      OBOP_DEFAULT_LANGUAGE=sv                  the language of the sign-in screens before anyone is signed in
                                                (en, de, fr, pl, fi, sv or es; the setting under Customize wins after sign-in)
      OBOP_BLOB_UPLOADS_PER_10_MINUTES=500      how many pictures and files one principal may upload in ten minutes (1 to 1000, default 40;
                                                for a bulk load, then put back; read once at start, a bad value stops the start;
                                                docs/DEPLOY.md, The upload limit)
  migrate jobs [--db URL]                       install the job schema (ledger step jobs/0001) that the roles scheduler, workers and jobs of `serve` need
  migrate status | verify | plan [--dry-run] | run [--dry-run] [--db URL]
                                                schema version of a database, the migration ledger (what ran, when, by whom, with
                                                which checksum) and the steps that upgrade it; `verify` compares ledger, code and
                                                version and exits non-zero on drift (a step edited after it ran); `plan` stores the
                                                plan in the database (--dry-run only prints it); `run` applies the steps (on PostgreSQL
                                                only through the gates below; with nothing pending it just says so). `serve` refuses a
                                                database that needs steps unless started with --auto-migrate (default: on for SQLite,
                                                off for PostgreSQL; OBOP_AUTO_MIGRATE=0|1), which takes a verified backup first when
                                                OBOP_BACKUP_DIR is set
  backup --db URL --out DIR|FILE [--plain | --encrypted]
                                                consistent logical backup, streamed. With OBOP_BACKUP_KEY (or OBOP_SECRET_KEY) it is
                                                format 2: gzip JSON lines sealed in chunks with ChaCha20-Poly1305 and a manifest with
                                                a MAC (.obbk). Without a key it is format 1 (plain gzip + checksums) and says so.
                                                --plain forces format 1, --encrypted refuses to write without a key
  backup verify FILE [--structure-only] [--canary TEXT] [--allow-plain]
                                                check a backup: checksums, format, counts; a sealed backup is opened with its key and
                                                every chunk and the manifest are authenticated (exit 3, restore_key_required, without
                                                the key). Where a key is configured a plain backup is refused (exit 4, backup_not_sealed:
                                                anyone who can write the directory could have made it) unless --allow-plain says you
                                                vouch for it. --structure-only checks a sealed file without a key (integrity, not
                                                authenticity). --canary TEXT fails if the text is in a sealed file as stored, and always
                                                for a plain backup (nothing is hidden in it)
  restore --db URL --from FILE [--force] [--dry-run] [--allow-plain]
                                                restore into an empty database (--force replaces what is there); a sealed backup
                                                needs its key (exit 3, restore_key_required, and nothing is written, not even the
                                                target database, without it); exit 5, restore_files_failed: the records are in, an
                                                uploaded file could not be written, run it again with --force; exit 8,
                                                restore_modules_failed: the records are in, a module's tables are not (D99), run it
                                                again with --force, which wipes the module's schema and writes it again. A backup of
                                                module tables needs the module schemas and roles made first (obop modules sql provision)
  backup run [--db URL] [--out DIR] [--copy-to DIR]... [--copy-delete] [--keep-daily N] [--keep-weekly N] [--keep-monthly N]
      [--max-age-days N] [--reason scheduled|manual] [--plain]
                                                the whole scheduled job once (cron, or a platform's job): back up, read the backup
                                                back and authenticate it, record it, copy it to every --copy-to (OBOP_BACKUP_COPY_DIR)
                                                reading each copy back, and apply retention to the scheduled ones (default 35 daily,
                                                12 monthly, none older than 400 days). `serve` runs the same job on its own timer
                                                with OBOP_BACKUP_SCHEDULE=24h. A --copy-to that is the --out directory is refused
  backup list | prune [--dry-run] [--no-sinks] [--keep-daily N] [--keep-weekly N] [--keep-monthly N] [--max-age-days N] [--copy-to DIR]... [--db URL]
                                                what the instance recorded having taken; apply retention now (--dry-run prints the
                                                plan of the real run; without the sink configured nothing recorded as copied off the
                                                host is removed unless --no-sinks)
  migrate rehearse --from BACKUP [--scratch URL] [--out RECEIPT] [--allow-plain]
                                                restore the backup into a scratch database (never the production one), run the plan
                                                there with the drill's checks, report time, longest transaction and records; --out
                                                writes a receipt signed with the server key for `migrate run --rehearsal` (it names the
                                                database the backup came from and the engine it ran on; give --scratch a database of
                                                the same kind as production to time its statements)
  migrate run [--dry-run] [--gates strict|relaxed] [--backup FILE | --backup-dir DIR] [--rehearsal RECEIPT] [--window] [--disk-ok] [--allow-plain]
                                                on PostgreSQL (strict) refuses unless a verified backup of this database under 24
                                                hours old exists (one is taken into --backup-dir / OBOP_BACKUP_DIR), `migrate plan`
                                                stored this plan, the disk has room, a rehearsal on a backup of this database passed
                                                and the ledger is clean; records the backup and a restore point in the ledger and a
                                                `migration_run` line in the security log. With nothing pending it asks for none of it.
                                                --dry-run needs none of it: it lists what would refuse a real run and what each
                                                step would do. On SQLite the same checks warn. A customer build whose modules own SQL (D99)
                                                also runs their SQL steps after obop's own, in the same run and under the same gates, as the
                                                owner role (`obop serve` never runs them; `modules check` reads them with the SQL lint)
  migrate rollback --from BACKUP --reason TEXT [--yes] [--other-database] [--allow-plain] [--db URL]
                                                replace the database with a verified backup of it and record why in the ledger and the
                                                security log, in the same transaction as the restore (forward-only migrations: this
                                                is the way back); a backup of another database is refused unless --other-database
  drill BACKUP [--scratch URL|temp] [--keep] [--migrate] [--record-in URL] [--plane NAME] [--allow-plain]
  drill BACKUP ... --record-later FILE | drill --record-from FILE --server ok|skipped|failed --record-in URL
                                                restore BACKUP into a scratch database and check the copy (counts, a digest of every
                                                record, schema, ledger, accounts, sealed secrets, uploaded files, a read/write set);
                                                prints the measured recovery point and time; exits non-zero unless every check passes
                                                (3: the sealed backup's key is not configured; 4: a plain backup where a key is
                                                configured). A lent scratch database is emptied again, uploaded files included.
                                                --record-later keeps the result for a script that has one more check to make;
                                                --record-from adds that check and records it
  storage layout plan MODEL [--revert] [--dry-run] | rehearse MODEL --from BACKUP --scratch URL [--revert] [--out FILE]
  storage layout apply|revert MODEL [--dry-run] [--gates strict|relaxed] [--backup FILE] [--backup-dir DIR]
                                                [--rehearsal FILE] [--window] [--disk-ok] [--owner-db URL] [--allow-plain]
                                                convert a model that declares layout = \"typed\" from documents to its own
                                                PostgreSQL table, and back (D104 Decision 9). CLI only. `plan` lists, without a value,
                                                every record and field the table cannot hold and stores the plan; `rehearse` runs
                                                the swap and the way back on a restore of a backup into a scratch database, compares
                                                the exports and measures the pause of the model's writes; `apply` and `revert` need,
                                                as `migrate run` does: a verified backup under 24 hours old, the stored plan, room on
                                                the disk, the receipt, a free migration lock and --window above 1,000,000 records
                                                (a model with no records needs none). One transaction: a failure leaves the layout
                                                as it was. The writes of the model wait for it; other models' do not
  storage prune-indexes [--db URL] [--yes]     list the unique indexes (obop_uq_*) that no installed model declares, and
                                                drop them with --yes (each logged as storage_index_dropped)
  storage indexes [--db URL] [--json]          the declared and automatic indexes: wanted, valid, invalid, building, missing, orphan, unmanaged
  storage index build [--db URL] [--owner-db]  build the missing or invalid ones, one concurrent statement each (OBOP_INDEX_BUILD=on does it
                                                on a timer); --owner-db uses OBOP_DATABASE_OWNER_URL, for a role that does not own the table
  storage index prune [--db URL] [--owner-db] [--yes]
                                                list the obop_ix_ indexes that no installed model wants, and drop them with --yes
  storage check [--db URL] [--plane NAME] [--strict]
                                                WAL archiving, TLS and durability settings of the PostgreSQL host; age of the last
                                                verified backup, its off-host copy and its drill; the storage-encryption attestation
  storage drive-authorize [--scope drive.file|drive.readonly|drive]
                                                get the refresh token for uploaded files on Google Drive (OBOP_GDRIVE_CLIENT_ID and
                                                OBOP_GDRIVE_CLIENT_SECRET set): prints a link, waits for the browser on a loopback
                                                port, prints the token once (OBOP_BLOB_STORE=gdrive://FOLDER_ID, docs/DEPLOY.md)
  storage drive-folder NAME [--parent ID]       create the Drive folder for uploaded files (as this app, which the drive.file scope
                                                can use) and print its id
  storage attest --host H --provider P --mechanism M --custody C --readers R --evidence E [--plane NAME] [--by WHO]
  storage show                                  record that the storage of a plane is encrypted at rest (AES-256 or stronger, keys
                                                held outside the reach of database operators): an attestation by a person (--by, default
                                                the operating system user), not a verification; written to the security log; lists
                                                attestations and drills
  update check | status [--db URL]              the running core version, the published releases, whether the installed modules fit each
                                                (their core ranges), and the state of the last update request; never contacts anything
                                                but the release feed (OBOP_UPDATE_FEED, default https://obop.dev/api/releases)
  update start --to VERSION --yes [--skip-backup]
                                                managed instances: back up (OBOP_BACKUP_DIR), then ask the control plane (OBOP_UPDATE_URL,
                                                OBOP_UPDATE_TOKEN) to upgrade this instance to a published release
  update rollback --yes                         ask the control plane to put the previous version back
  platform release publish --version V --image REF [--notes T | --notes-file F] [--min-from V] [--signing-key FILE] [--db URL]
  platform release keygen --out FILE            a new release key (Ed25519, PKCS#8) for --signing-key; prints the public key
  platform release list | withdraw V            the releases instances read at /api/releases
  platform register-instance SLUG --url URL [--external-id ID] [--image REF] [--token-stdin]
  platform update-token SLUG [--revoke]         register an instance this control plane did not create, or issue a new update token
  platform upgrade-instances --image TAG [--only SLUG] [--dry-run] [--db URL] [--provisioner sliplane]
                                                move every running instance to a published image, one at a time, each after the
                                                previous one is healthy; stops at the first failure. TAG is a commit tag
                                                (ghcr.io/spacecorps/obop:TAG) or a full image reference; --only picks one instance
                                                (a try-out, or a rollback). Needs the same settings as platform serve
  secrets status [--db URL]                     which key seals how many stored secrets
  secrets rotate [--db URL] [--dry-run] [--batch N] [--max-batches N] [--skip-unopenable]
                                                re-seal every secret with the current OBOP_SECRET_KEY (earlier keys in
                                                OBOP_SECRET_KEY_PREVIOUS); safe while serving, resumable
  connectors purge                              remove flow logs and runs older than their retention (also done daily by serve)
                                                OBOP_SECRET_KEY encrypts connection credentials; OBOP_PUBLIC_URL is the address webhooks and
                                                OAuth redirects use; OBOP_CONNECTORS_ALLOW_LOOPBACK=1 allows loopback targets (tests only)
  site seed                                     fill an empty instance with an invented demo shop and blog
  site set KEY VALUE | site show                set or list the site settings (title, accent, default_lang ...)
  mcp [--token TOKEN]                           MCP server on stdio (token or OBOP_TOKEN)
  import oas --from OAS.db [--documents DIR] [--dry-run] [--post] [--default-account-types | --account-types FILE]
      [--allow-broken-chain] [--db URL] [--token TOKEN]
                                                import an open-accounting-sweden SQLite file (docs/spec/accounting-se.md 5): company,
                                                accounts, vouchers with entries (drafts, original series and number in `reference`),
                                                customers and receipts (SHA-256 checked). --post then runs the real post action as you
                                                (needs accounting.approver; an agent is refused) in OAS order and checks the trial
                                                balance against OAS. --dry-run lists what would happen and every skipped table; a
                                                re-run only adds what is missing. CLI-only operator command
  sie export --year YYYY [--out FILE] [--db URL] [--token TOKEN]
                                                write a SIE 4 file (CP437) of the posted moves of the fiscal year that starts in
                                                YYYY (calendar year if there is none), with the company of accounting_se_company
                                                when installed; needs accounting.user. The typed command is sie_exchange.export
  import timeline FILE [--vehicle V] [--since YYYY-MM-DD] [--dry-run] [--allow-straight-line] [--db URL] [--token TOKEN]
                                                the drives in a Google Timeline export (Maps on the phone: Timeline, Export Timeline data)
                                                become Mileage trips of the token's person, in state `ended`; you then set `purpose` on
                                                the ones that were for work and submit them, and discard the rest. The server computes
                                                the distance from the points. --dry-run lists the drives and writes nothing; a drive
                                                with no recorded path (only its two ends) is skipped unless --allow-straight-line;
                                                running it again on the same file creates nothing twice. Needs mileage.driver
  sie import FILE [--dry-run] [--post] [--default-account-types | --account-types FILE] [--db URL] [--token TOKEN]
                                                import a SIE 4 file: missing accounts (types UNVERIFIED, you confirm them), one journal
                                                per series, draft moves with series and number in `reference`. --post runs the real
                                                post action as you (accounting.approver; an agent is refused) in file order. Re-runs
                                                create nothing new; the per account totals are checked against the file. --dry-run
                                                writes nothing. The typed command is sie_exchange.import (no --post)
  import MODEL FILE.csv [--token TOKEN] [--mode partial] [--dry-run] [--key KEY]
                                                create many records of MODEL from a CSV file (header = field names, references by id,
                                                numbers, decimals and date-times as text, UTF-8, at most 1000 rows and 1 MiB) through bulk_create, with every
                                                check of create. By default one bad row creates nothing; --mode partial keeps the good
                                                rows; --dry-run only checks; --key makes a retry return the first answer
                                                with --source-system S --source-table T --source-ids FILE (one source id per data row,
                                                one per line) the records are also entered in the import map, so a re-run reports
                                                `already imported` and creates nothing; --on-existing error refuses such rows instead
  upsert MODEL FILE [--by id|F1,F2] [--token TOKEN] [--mode partial] [--dry-run] [--key KEY]
                                                create or update many records of MODEL from a CSV file (header = field names; with
                                                --by id the column id) or a .json list of objects, through bulk_upsert (at most 1000
                                                rows). --by id (the default): each row names a record that exists, an unknown id is
                                                refused; --by F1,F2 (the fields of one unique rule): a row whose key is stored updates
                                                that record, any other row creates one. Every row gets the checks and guards of create
                                                or update; a row that changes nothing writes no history and no audit entry. --mode
                                                partial, --dry-run and --key work as for import
  bulk-delete MODEL FILE [--by id|F1,F2] [--token TOKEN] [--mode partial] [--dry-run] [--key KEY]
                                                delete many records of MODEL through bulk_delete (at most 1000): FILE has one record id
                                                a line, or is a .json list of ids or (with --by F1,F2) of objects with the key fields.
                                                A record that is not there, or that you may not see, is counted as missing. An agent
                                                token only proposes the call
  import-map search --source-system S --source-table T --source-id ID [--model M] [--token TOKEN]
                                                the record a source key became (JSON; check `total`); needs api.import_map_read
  import-map get MODEL ID [--token TOKEN]       the source keys of a record (JSON list; empty when none or not readable)
  commands [--token TOKEN]                      list the commands visible to a token
  openapi [--out FILE]                          the OpenAPI 3.1 document of an instance (the linked modules: every command of every
                                                model that has a list command; a placeholder address), the same bytes on every run;
                                                no database. `web/packages/client` is generated from it; to refresh the committed
                                                copy: obop openapi --out web/packages/client/openapi.json
  call [--token TOKEN] <model> <command> [k=v...]
                                                values are text, converted by field type; for list and search
                                                filter, order and aggregate are JSON text (in single quotes);
                                                search also takes after (the next of the previous page, with the same
                                                filter and order), total=exact|estimate|none and updated_since
  call [--token TOKEN] --all <model> search [k=v...]
                                                every matching row, one JSON object per line, read page by page by the
                                                cursor (limit is the page size, default 1000); the last line is
                                                _stream_end N (with denied, and next_since for updated_since), and
                                                output without it was cut or failed
  upload FILE --field MODEL.FIELD [--record ID] [--content-type TYPE] [--url URL] [--token TOKEN]
                                                store FILE as an upload for the image or file field MODEL.FIELD, with the checks of
                                                POST /api/blobs (type, size, the groups of the field), and print its id, type, size
                                                and SHA-256 as JSON; --record ID then sets that field of the record (the `update`
                                                command, as you). The type is taken from the file name unless --content-type says it.
                                                With --url https://HOST (or OBOP_URL) the file goes to that running instance over
                                                its REST API, not into the database of --db. An upload that no record takes is
                                                removed after a day
global options
  --db URL              sqlite://obop.db (default, local), postgres://user:pass@host/db, memory:
                        (or OBOP_DATABASE_URL)
  --demo                add fake demo data (done automatically for an empty SQLite database)
  --dev-auth            use the fixed dev tokens dev-admin, dev-sales, dev-agent (localhost only)";

type Exit = Result<(), ExitCode>;

fn fail(msg: &str) -> ExitCode {
    eprintln!("{msg}");
    ExitCode::FAILURE
}

/// The line and the exit status of a command whose call failed. Both are decided with the
/// answers of the other surfaces (`obop_commands::errors::classify_with`): the documented
/// `error: Handler("...")` line and status 1 for the errors that have always existed, and for a
/// call whose request met a refusal of the store (D74) the code word, what became of the call's
/// own changes and status 75, "try again later". `seen` is what the request did to the store
/// (`errors::requested` ran the call).
fn call_failure_line(e: &obop_commands::CallError, seen: &errors::Outcome) -> (String, u8) {
    let c = errors::classify_with(e, seen);
    (format!("error: {}", c.cli), c.exit)
}

fn call_failure(e: &obop_commands::CallError, seen: &errors::Outcome) -> ExitCode {
    let (line, status) = call_failure_line(e, seen);
    eprintln!("{line}");
    ExitCode::from(status)
}

/// A call that returned an answer, but whose request met a refusal of the store that the answer
/// rests on (a read that came back empty): the same line and status as a failed call, never a
/// result that looks complete. `None` when the answer stands.
fn refused_answer(seen: &errors::Outcome) -> Option<ExitCode> {
    let c = errors::storage_outcome(seen, false)?;
    eprintln!("error: {}", c.cli);
    Some(ExitCode::from(c.exit))
}

/// The whole `obop` command line: reads the arguments and the environment of this process, does
/// what `obop <command>` does and returns its exit status. Nothing about the command line, its
/// exit statuses or its environment variables is decided anywhere else: the `obop` binary only
/// calls this, with `Build::stock()`; a customer's binary calls it with the modules it compiles in.
pub fn run(build: Build) -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Operator commands that work on a whole database: migrate, backup, restore, secrets.
    if let Some(code) = ops::dispatch(&args, &build) {
        return code;
    }
    let args = ops::take_migrate_flags(args);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    // `obop admin brand` has repeatable `--title LANG=TEXT` and `--message LANG=TEXT`, where the
    // global options of the same names take one value each for `status incident`: its flags are
    // pulled out first, and only for that command.
    let (brand_flags, args) = match brand_cmd::take_flags(args) {
        Ok(taken) => taken,
        Err(e) => return brand_cmd::misuse(&format!("error: {e}")),
    };
    let (db, args) = take_opt(&args, "--db");
    let (token, args) = take_opt(&args, "--token");
    let (scopes, args) = take_opt(&args, "--scopes");
    let (groups, args) = take_opt(&args, "--groups");
    let (label, args) = take_opt(&args, "--label");
    let (addr, args) = take_opt(&args, "--addr");
    let (static_dir, args) = take_opt(&args, "--static");
    let (roles, args) = take_opt(&args, "--roles");
    let (provisioner, args) = take_opt(&args, "--provisioner");
    let (instance_static, args) = take_opt(&args, "--instance-static");
    let (title, args) = take_opt(&args, "--title");
    let (impact, args) = take_opt(&args, "--impact");
    let (inc_status, args) = take_opt(&args, "--status");
    let (components, args) = take_opt(&args, "--components");
    let (message, args) = take_opt(&args, "--message");
    let (admin_prefix, args) = take_opt(&args, "--admin-prefix");
    let (out_file, args) = take_opt(&args, "--out");
    let (note, args) = take_opt(&args, "--note");
    let (mode, args) = take_opt(&args, "--mode");
    let (idem_key, args) = take_opt(&args, "--key");
    let (by_key, args) = take_opt(&args, "--by");
    let (src_system, args) = take_opt(&args, "--source-system");
    let (src_table, args) = take_opt(&args, "--source-table");
    let (src_ids, args) = take_opt(&args, "--source-ids");
    let (on_existing, args) = take_opt(&args, "--on-existing");
    let (map_model, args) = take_opt(&args, "--model");
    let (map_id, args) = take_opt(&args, "--source-id");
    let (oas_from, args) = take_opt(&args, "--from");
    let (oas_documents, args) = take_opt(&args, "--documents");
    let (oas_types, args) = take_opt(&args, "--account-types");
    let (tl_vehicle, args) = take_opt(&args, "--vehicle");
    let (tl_since, args) = take_opt(&args, "--since");
    let (sie_year, args) = take_opt(&args, "--year");
    let (sso_tenant, args) = take_opt(&args, "--tenant");
    let (sso_client, args) = take_opt(&args, "--client-id");
    let (up_field, args) = take_opt(&args, "--field");
    let (up_record, args) = take_opt(&args, "--record");
    let (up_type, args) = take_opt(&args, "--content-type");
    let (up_url, args) = take_opt(&args, "--url");
    let (route_caller, args) = take_opt(&args, "--caller");
    let subject_flag = args.contains(&"--subject");
    let (erase_subject, args) = take_opt(&args, "--subject");
    // `--subject` takes the next word whatever it is, so a forgotten key would swallow `--dry-run`
    // and turn a dry run into a real erase: the erase command refuses a value that is missing or
    // is a flag (a key that begins with two hyphens is not a key).
    let erase_subject_bad = subject_flag && erase_subject.is_none_or(|v| v.starts_with("--"));
    let (flags, args): (Vec<&str>, Vec<&str>) = args.into_iter().partition(|a| {
        matches!(
            *a,
            "--demo"
                | "--dev-auth"
                | "--all-groups"
                | "--public-site"
                | "--trust-proxy"
                | "--complete"
                | "--catalog"
                | "--json"
                | "--dry-run"
                | "--secret-stdin"
                | "--disabled"
                | "--enabled"
                | "--post"
                | "--allow-broken-chain"
                | "--default-account-types"
                | "--allow-straight-line"
                | "--all"
                | "--list"
        )
    });
    let has = |f: &str| flags.contains(&f);
    // An address of the command's own is a direct address, unless the command serves (the rule is
    // in ops.rs). Decided from the parsed command, not from where the words stand: `obop --db URL
    // serve` and `obop serve --db URL` are the same command.
    let serving = matches!(args.as_slice(), ["serve"] | ["platform", "serve"]);
    if !serving && let Some(d) = db {
        ops::apply_address_rule(&[d]);
    }
    let opts = Opts {
        db: db
            .map(String::from)
            .or_else(|| std::env::var("OBOP_DATABASE_URL").ok()),
        token: token
            .map(String::from)
            .or_else(|| std::env::var("OBOP_TOKEN").ok()),
        demo: has("--demo"),
        dev_auth: has("--dev-auth"),
        public_site: has("--public-site") || env_flag("OBOP_PUBLIC_SITE"),
        trust_proxy: has("--trust-proxy") || env_flag("OBOP_TRUST_PROXY"),
        admin_prefix: admin_prefix
            .map(String::from)
            .or_else(|| std::env::var("OBOP_ADMIN_PREFIX").ok())
            .unwrap_or_else(|| "/admin".into()),
        build,
    };
    let result = match args.as_slice() {
        [] | ["--version"] => {
            // The commit is set by build.rs (the environment, else git, else "unknown").
            println!(
                "{}",
                build_commit::version_line(
                    obop_types::NAME,
                    obop_types::CORE_VERSION,
                    env!("OBOP_BUILD_COMMIT")
                )
            );
            // A stock build has no more lines. A customer build names itself and its modules.
            for line in opts.build.version_lines() {
                println!("{line}");
            }
            Ok(())
        }
        ["modules", "check"] => modules_check(&opts.build),
        ["modules", "check", files @ ..] => {
            modules_check_files_for(&opts.build, files, has("--complete"), has("--catalog"))
        }
        ["modules", "describe", files @ ..] => {
            match modules_describe::render(files, has("--json")) {
                Ok(text) => {
                    print!("{text}");
                    Ok(())
                }
                Err(e) => {
                    eprintln!("{e}");
                    Err(ExitCode::FAILURE)
                }
            }
        }
        ["modules", "labels", target, lang] => memory_app(&opts.build).and_then(|app| {
            obop_pkg::files::template_for(target, lang, &app.modules)
                .map(|t| print!("{t}"))
                .map_err(|e| fail(&e))
        }),
        ["modules", "list"] => modules_list(&opts),
        ["modules", "sql", "provision"] => modules_sql_provision(&opts, has("--dry-run")),
        ["modules", "sql", "erase"] if erase_subject_bad => Err(fail(
            "error: --subject needs a value, the key of the person (not a flag): obop modules sql erase --subject KEY [--dry-run]",
        )),
        ["modules", "sql", "erase"] => {
            erase_cmd::modules_sql_erase(&opts, erase_subject, has("--dry-run"), has("--list"))
        }
        ["modules", "tree"] => modules_tree(&opts, None),
        ["modules", "tree", id] => modules_tree(&opts, Some(id)),
        ["modules", "plan", target] => modules_plan(&opts, target),
        ["modules", "market"] => modules_market(&opts),
        ["modules", "install", file] => modules_install(&opts, Some(file), None),
        ["modules", "install-from", id] => modules_install(&opts, None, Some(id)),
        ["modules", "uninstall", id] => modules_uninstall(&opts, id),
        ["modules", "updates"] => modules_updates(&opts),
        ["modules", "update", id] => modules_update(&opts, Some(id)),
        ["modules", "update-all"] => modules_update(&opts, None),
        ["modules", "rollback", id] => modules_rollback(&opts, id),
        ["sequences", "backfill"] => sequences_backfill(&opts, None, None),
        ["sequences", "backfill", model] => sequences_backfill(&opts, Some(model), None),
        ["sequences", "backfill", model, field] => {
            sequences_backfill(&opts, Some(model), Some(field))
        }
        ["admin", "reset-mfa", user] => admin_reset_mfa(&opts, user),
        ["admin", "users"] => accounts_cmd::users(&opts),
        ["admin", "groups", user] => accounts_cmd::groups(&opts, user, groups),
        ["admin", "offboard", user] => accounts_cmd::offboard(&opts, user, note),
        ["admin", "disable", user] => accounts_cmd::disable(&opts, user, true),
        ["admin", "enable", user] => accounts_cmd::disable(&opts, user, false),
        ["admin", "sso", "status"] => accounts_cmd::sso_status(&opts),
        ["admin", "sso", "configure"] => accounts_cmd::sso_configure(
            &opts,
            sso_tenant,
            sso_client,
            has("--secret-stdin"),
            match (has("--enabled"), has("--disabled")) {
                (true, true) => {
                    return fail("give --enabled or --disabled, not both");
                }
                (true, false) => Some(true),
                (false, true) => Some(false),
                (false, false) => None,
            },
        ),
        ["admin", "brand", words @ ..] => {
            // A `--title` or `--message` that reached the global options was not given right after
            // `admin brand`; ignoring it would drop a field of the call without a word.
            if title.is_some() || message.is_some() {
                return brand_cmd::misuse(
                    "error: give --title and --message after `admin brand`, as LANG=TEXT, once for each language",
                );
            }
            brand_cmd::run(
                &opts,
                words,
                brand_flags.unwrap_or_default(),
                oas_from,
                has("--dry-run"),
            )
        }
        ["admin", "sso", "clear"] => accounts_cmd::sso_clear(&opts),
        ["admin", "sso", "set", setting, value] => accounts_cmd::sso_set(&opts, setting, value),
        ["admin", "sso", "grants", words @ ..] => {
            accounts_cmd::sso_grants(&opts, words, has("--dry-run"), out_file)
        }
        ["admin", "sso", verb @ ("bind" | "unbind" | "only"), user] => {
            accounts_cmd::sso_account(&opts, verb, user, None)
        }
        ["admin", "sso", verb @ ("bind" | "only"), user, arg] => {
            accounts_cmd::sso_account(&opts, verb, user, Some(arg))
        }
        ["admin", "import", file] => accounts_cmd::import(&opts, file, has("--dry-run"), out_file),
        ["admin", "create", user] => admin_create(&opts, user, groups, has("--all-groups")),
        ["agent-token", user] => agent_token(&opts, user, scopes, label),
        ["service-key", "hash"] => service_key_hash(),
        ["serve"] => serve(&opts, addr, static_dir, roles),
        ["platform", "serve"] => {
            platform_serve(&opts, addr, static_dir, provisioner, instance_static)
        }
        [
            "status",
            "incident",
            verb @ ("create" | "update" | "resolve" | "list"),
            rest @ ..,
        ] if rest.len() <= 1 => status_incident(
            &opts,
            verb,
            &IncidentArgs {
                id: rest.first().copied(),
                title,
                impact,
                status: inc_status,
                components,
                message,
            },
        ),
        ["connectors", "purge"] => connectors_purge(&opts),
        ["site", "seed"] => site_seed(&opts),
        ["site", "show"] => site_show(&opts),
        ["site", "set", key, value] => site_set(&opts, key, value),
        ["import", "oas"] => match oas_from {
            Some(from) => import_oas::run_cli(
                &opts,
                &import_oas::Args {
                    from,
                    documents: oas_documents,
                    dry_run: has("--dry-run"),
                    post: has("--post"),
                    allow_broken_chain: has("--allow-broken-chain"),
                    default_account_types: has("--default-account-types"),
                    account_types: oas_types,
                },
            ),
            None => Err(fail(
                "usage: obop import oas --from OAS.db [--documents DIR] [--dry-run] [--post]",
            )),
        },
        ["import", "timeline", file] => import_timeline::run_cli(
            &opts,
            &import_timeline::Args {
                file,
                vehicle: tl_vehicle,
                since: tl_since,
                dry_run: has("--dry-run"),
                allow_straight_line: has("--allow-straight-line"),
            },
        ),
        ["sie", "export"] => match sie_year {
            Some(year) => sie::export_cli(
                &opts,
                &sie::ExportArgs {
                    year,
                    out: out_file,
                },
            ),
            None => Err(fail(
                "usage: obop sie export --year YYYY [--out FILE] [--db URL] [--token TOKEN]",
            )),
        },
        ["sie", "import", file] => sie::import_cli(
            &opts,
            &sie::ImportArgs {
                file,
                dry_run: has("--dry-run"),
                post: has("--post"),
                default_account_types: has("--default-account-types"),
                account_types: oas_types,
            },
        ),
        ["upsert", model, file] => bulk_cmd::upsert(
            &opts,
            &bulk_cmd::Args {
                model,
                file,
                by: by_key,
                mode,
                dry_run: has("--dry-run"),
                key: idem_key,
            },
        ),
        ["bulk-delete", model, file] => bulk_cmd::delete(
            &opts,
            &bulk_cmd::Args {
                model,
                file,
                by: by_key,
                mode,
                dry_run: has("--dry-run"),
                key: idem_key,
            },
        ),
        ["import", model, file] => import_cmd::run(
            &opts,
            &import_cmd::Args {
                model,
                file,
                mode,
                dry_run: has("--dry-run"),
                key: idem_key,
                source: match (src_system, src_table, src_ids) {
                    (None, None, None) => None,
                    (Some(system), Some(table), Some(ids_file)) => Some(import_cmd::Source {
                        system,
                        table,
                        ids_file,
                    }),
                    _ => {
                        return fail(
                            "give --source-system, --source-table and --source-ids together",
                        );
                    }
                },
                on_existing,
            },
        ),
        ["import-map", "search"] => {
            import_map_search(&opts, (src_system, src_table, map_id), map_model)
        }
        ["import-map", "get", model, id] => call(
            &opts,
            "import_map",
            "get",
            &[&format!("model={model}"), &format!("id={id}")],
        ),
        ["routes", "status"] => routes_cmd::status(&opts, None, route_caller, has("--json")),
        ["routes", "openapi", contract] => routes_cmd::openapi(&opts, contract, out_file),
        ["routes", "status", id] => {
            routes_cmd::status(&opts, Some(id), route_caller, has("--json"))
        }
        ["mcp"] => mcp(&opts),
        ["commands"] => commands(&opts),
        ["openapi"] => openapi_cmd::run(&opts.build, out_file),
        ["call", model, "search", kv @ ..] if has("--all") => call_all(&opts, model, kv),
        ["call", model, command, kv @ ..] => call(&opts, model, command, kv),
        ["upload", file] => {
            let url = up_url.map(String::from).or_else(|| {
                std::env::var("OBOP_URL")
                    .ok()
                    .filter(|u| !u.trim().is_empty())
            });
            upload_cmd::run(
                &opts,
                &upload_cmd::Args {
                    file,
                    field: up_field,
                    record: up_record,
                    content_type: up_type,
                    url: url.as_deref(),
                },
            )
        }
        ["upload", ..] => {
            eprintln!("{}", upload_cmd::USAGE);
            Err(ExitCode::from(2))
        }
        _ => {
            eprintln!("{USAGE}");
            Err(ExitCode::from(2))
        }
    };
    result.map_or_else(|c| c, |()| ExitCode::SUCCESS)
}

struct Opts {
    db: Option<String>,
    token: Option<String>,
    demo: bool,
    dev_auth: bool,
    /// Serve the public website and shop at `/` and move the backoffice to `admin_prefix`.
    public_site: bool,
    trust_proxy: bool,
    admin_prefix: String,
    /// The modules this binary is built with (D98): every command that opens an app uses it.
    build: Build,
}

fn env_flag(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| matches!(v.trim(), "1" | "true" | "yes" | "on"))
}

/// Pull `--flag value` out of the argument list.
fn take_opt<'a>(args: &[&'a str], flag: &str) -> (Option<&'a str>, Vec<&'a str>) {
    let mut rest = Vec::new();
    let mut found = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if *a == flag {
            found = it.next().copied();
        } else {
            rest.push(*a);
        }
    }
    (found, rest)
}

fn csv(s: Option<&str>) -> Vec<String> {
    s.map(|s| {
        s.split(',')
            .map(str::trim)
            .filter(|x| !x.is_empty())
            .map(String::from)
            .collect()
    })
    .unwrap_or_default()
}

/// Open the configured database; default is a local SQLite file. Fake demo data goes into an
/// empty SQLite database, or into any database when `--demo` is given.
fn open_app(o: &Opts) -> Result<App, ExitCode> {
    open_app_with(o, true)
}

/// `seed_allowed` false keeps the demo data out of a SQLite database that is about to receive
/// real records (the importers).
fn open_app_with(o: &Opts, seed_allowed: bool) -> Result<App, ExitCode> {
    // The upload limit of the operator's setting is read and checked first, so that a typo stops
    // the start before the database is opened (or migrated). `open_app_with` is the setting's only
    // reader: the commands that open the database without it (`migrate`, `backup`, `restore`,
    // `platform serve`, ...) never read the setting (D109, decision 2).
    let upload_limit =
        obop_commands::blobs::upload_limit_from_env().map_err(|e| fail(&format!("error: {e}")))?;
    let url = o.db.clone().unwrap_or_else(|| "sqlite://obop.db".into());
    let store = obop_commands::Store::open(&url)
        .map_err(|e| fail(&format!("cannot open database: {e}")))?;
    // An empty database is stamped with the schema version; one from the future is refused; one
    // that needs migration steps gets them (--auto-migrate) or the command to run them.
    ops::guard_database_with(&store.backend(), &url, &o.build)?;
    eprintln!("database: {}", store.backend_kind());
    let seed = seed_allowed && (o.demo || store.backend_kind() == "sqlite");
    // The modules that own SQL, with the module pool, so that the backups taken from here hold
    // their rows (D99, S3a). Opening a pool checks the roles and the links of every module, one
    // statement at a time, and takes as long as the serving pool does; it runs beside the build
    // of the app, which opens the serving pool, so that the two waits overlap instead of adding
    // up (D108). Its refusal is still reported after the build's and the zones', as before.
    // The backup pool's thread reads the module records on the record store's own pool while the
    // build registers the modules on it (indexes, layouts): with one connection in that pool the
    // thread would wait for the build for as long as the build holds it, and the acquire timeout
    // could end the wait in a refusal that the old order never gave. So the overlap is only for a
    // pool of two connections or more that may queue a caller (`OBOP_DB_MAX_WAITERS` above 0:
    // with 0 a call that finds no free connection is refused at once); otherwise the order is
    // the old one (D108, T4).
    let kind = store.backend_kind();
    let backend = store.backend();
    let beside = kind == "postgres" && main_pool_has_a_spare_connection();
    let (app, modules) = if beside {
        std::thread::scope(|scope| {
            let backups = scope.spawn(|| o.build.module_backup(kind, Some(&*backend)));
            // The build's result first, and the thread joined on every path: a refusal of the
            // build wins over a panic of the thread, as it won before (exit 2, not 101); a panic
            // of the thread with a build that went well is raised again here.
            let built = build_app(store, o);
            let joined = backups.join();
            let app = built?;
            let modules = joined
                .unwrap_or_else(|p| std::panic::resume_unwind(p))
                .map_err(|e| fail(&format!("error: {e}")))?;
            Ok::<_, ExitCode>((app, modules))
        })?
    } else {
        let app = build_app(store, o)?;
        let modules = o
            .build
            .module_backup(app.store.backend_kind(), Some(&*app.store.backend()))
            .map_err(|e| fail(&format!("error: {e}")))?;
        (app, modules)
    };
    // The operator's upload limit (`OBOP_BLOB_UPLOADS_PER_10_MINUTES`), once; unset changes nothing.
    app.set_upload_limit_from_setting(upload_limit)
        .map_err(|e| fail(&format!("error: {e}")))?;
    app.updater
        .set_backup(backup_cli::backup_fn(url.clone(), modules.clone()));
    // A module update that rewrites records is preceded by a verified backup (D73).
    let mut gate = backup_cli::GateSettings::from_env(app.store.backend_kind())
        .map_err(|e| fail(&format!("error: {e}")))?;
    gate.modules = modules;
    app.installer.set_gate(Arc::new(backup_cli::ModuleGate::new(
        store_backend_for_gate(&app),
        app.store.blobs(),
        gate,
    )));
    if seed {
        app.seed_demo();
    }
    Ok(app)
}

/// Build the app on the store, and apply the zones of the environment: the two steps of a start
/// whose refusals come before the backup pool's (D108).
fn build_app(store: obop_commands::Store, o: &Opts) -> Result<App, ExitCode> {
    let app = App::with_build(store, &o.build).map_err(|e| {
        eprintln!("error: {e}");
        ExitCode::from(2)
    })?;
    app.set_zones_from_env()
        .map_err(|e| fail(&format!("error: {e}")))?;
    Ok(app)
}

/// Does the record store's pool have a second connection, and may it queue a caller for it? Size
/// (`OBOP_DB_POOL_SIZE`, 1 to 64, default 8) above 1 and `OBOP_DB_MAX_WAITERS` (default 256)
/// above 0: with 0 a call that finds no free connection is refused at once, so the build and the
/// backup pool's thread could refuse each other (D108, T4).
fn pools_may_open_beside(cfg: &obop_storage::PgPoolConfig) -> bool {
    cfg.size > 1 && cfg.max_waiters > 0
}

/// [`pools_may_open_beside`] for the settings of the environment. The store was opened with the
/// same settings a moment ago, so a value that does not read is not met here; it counts as no,
/// which is the old order (D108, T4).
fn main_pool_has_a_spare_connection() -> bool {
    obop_storage::PgPoolConfig::from_env().is_ok_and(|c| pools_may_open_beside(&c))
}

/// [`open_app`] for a command that runs a caller's own commands (`obop call`, `obop mcp`): with
/// the job store, when this database has it, as a web node has (D100).
fn open_app_for_calls(o: &Opts) -> Result<App, ExitCode> {
    let app = open_app(o)?;
    let url = o.db.clone().unwrap_or_else(|| "sqlite://obop.db".into());
    jobs_host::attach(&app, &url).map_err(|e| fail(&format!("error: {e}")))?;
    Ok(app)
}

fn authenticator(app: &App, o: &Opts) -> Arc<dyn Authenticator> {
    if o.dev_auth {
        Arc::new(DevAuth::new(app))
    } else {
        let a = Auth::new(app.store.backend());
        // The set-up page (D96): the first administrator gets what `obop admin create NAME
        // --all-groups` gives, and nothing is turned on if that list has no administrator group.
        if let Err(e) = a.enable_setup(app.all_groups()) {
            eprintln!("the set-up page is off: {e}");
        }
        let auth: Arc<dyn Authenticator> = Arc::new(a);
        // The account administration commands (D69) run as the identity provider the instance
        // serves with.
        app.register_accounts(auth.clone());
        auth
    }
}

fn store_backend_for_gate(app: &App) -> Arc<dyn obop_storage::Backend> {
    app.store.backend()
}

/// The principal for CLI and MCP use: a real token, or a dev token with `--dev-auth`.
fn principal(app: &App, o: &Opts) -> Result<Principal, ExitCode> {
    let token = o
        .token
        .as_deref()
        .unwrap_or(if o.dev_auth { "dev-admin" } else { "" });
    // The lookup is a request of its own, so that a refusal of the store is told from a token that
    // is not valid: "no valid token", exit 1, sent a script that repeats on 75 away for ever, and
    // told the person that a good token was bad.
    let (found, seen) = errors::requested(|| authenticator(app, o).resolve(token));
    match found {
        Some(p) => Ok(p),
        None => match errors::storage_outcome(&seen, false) {
            Some(c) => {
                eprintln!("error: {}", c.cli);
                Err(ExitCode::from(c.exit))
            }
            None => Err(fail(
                "no valid token: pass --token (or OBOP_TOKEN); see `obop admin create` and `obop agent-token`",
            )),
        },
    }
}

/// An app of `build` over an in-memory store, for the commands that need the modules and no
/// database. A build that is refused ends the command as the open of a database does: the line
/// `error: ...` and status 2.
fn memory_app(build: &Build) -> Result<App, ExitCode> {
    App::inspect(build).map_err(|e| {
        eprintln!("error: {e}");
        ExitCode::from(2)
    })
}

/// The D41 install gate over every linked module: obop's own and the customer's of the build. A
/// customer module may also earn a warning (`warn`), which does not fail the command.
fn modules_check(build: &Build) -> Exit {
    let mut failed = false;
    for m in &memory_app(build)?.modules {
        for w in obop_registry::customer::warnings(m) {
            println!("warn  {}: {w}", m.id);
        }
        let violations = obop_registry::check_module(m);
        if violations.is_empty() {
            println!("ok    {}", m.id);
        } else {
            failed = true;
            for v in violations {
                println!("FAIL  {}: {}", v.path, v.problem);
            }
        }
    }
    if failed {
        Err(ExitCode::FAILURE)
    } else {
        Ok(())
    }
}

/// `obop modules check FILE...`: the parser, the D41 gate and the install-time rules that need no
/// database, for package files. Prints `ok` or the exact errors per file.
#[cfg(test)]
fn modules_check_files(files: &[&str], complete: bool) -> Exit {
    modules_check_files_with(files, complete, false)
}

#[cfg(test)]
fn modules_check_files_with(files: &[&str], complete: bool, catalog: bool) -> Exit {
    modules_check_files_for(&Build::stock(), files, complete, catalog)
}

/// The same, for the modules of `build`: a package may depend on a customer's module, and may not
/// take its id or its model names.
fn modules_check_files_for(build: &Build, files: &[&str], complete: bool, catalog: bool) -> Exit {
    let builtin = memory_app(build)?.modules;
    let mut failed = false;
    for f in files {
        let errors = match obop_pkg::files::read_source(std::path::Path::new(f)) {
            Ok(obop_pkg::files::Source::Package(text)) => {
                let r = obop_pkg::check_package(&text, &builtin, catalog);
                for w in &r.warnings {
                    println!("warn  {f}: {w}");
                }
                r.errors
            }
            Ok(obop_pkg::files::Source::Labels {
                stem,
                text,
                manifest,
                allow,
            }) => obop_pkg::files::check_labels_source(
                &stem,
                &text,
                manifest.as_deref(),
                &allow,
                complete,
                &builtin,
            ),
            Err(e) => vec![format!("cannot read: {e}")],
        };
        if errors.is_empty() {
            println!("ok    {f}");
        } else {
            failed = true;
            for e in errors {
                println!("FAIL  {f}: {e}");
            }
        }
    }
    if failed {
        Err(ExitCode::FAILURE)
    } else {
        Ok(())
    }
}

/// `obop modules sql provision` (D99, S1): the roles, schemas and grants of the modules of this
/// build that declare SQL, made with the owner role (`--db`) for the module login role that
/// `OBOP_DB_MODULE_ROLE` names. The login role is made by the operator beforehand. `--dry-run`
/// prints the statements and connects to nothing, for an operator who runs them by hand.
fn modules_sql_provision(o: &Opts, dry_run: bool) -> Exit {
    use obop_storage::modsql::{
        check_login_role, check_module_id, provision_linked, provision_sql_repeatable,
    };
    let ids = o.build.sql_module_ids();
    if ids.is_empty() {
        println!("no module of this build declares SQL of its own: nothing to provision");
        return Ok(());
    }
    let login = std::env::var("OBOP_DB_MODULE_ROLE")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| {
            fail("error: OBOP_DB_MODULE_ROLE names the login role of the module pool (the user of OBOP_MODULE_DATABASE_URL); set it")
        })?;
    check_login_role(&login).map_err(|e| fail(&format!("error: OBOP_DB_MODULE_ROLE: {e}")))?;
    for id in &ids {
        check_module_id(id).map_err(|e| fail(&format!("error: module {id}: {e}")))?;
    }
    if dry_run {
        // The only place the binary says what its modules declare, and it connects to nothing:
        // the locale of a database is fixed when it is made. The values must pass the build's
        // own check first, so that none of them can end its comment line.
        o.build
            .check_sessions()
            .map_err(|e| fail(&format!("error: {e}")))?;
        for (id, session) in o.build.sql_sessions(&ids) {
            println!("-- Module {id} declares: {session}.");
        }
        println!(
            "-- Run as the owner role of the database. The login role {login} must exist already."
        );
        println!(
            "-- It can be run again: a group that exists is kept. It does not check the result; the module pool does that at start-up."
        );
        println!("BEGIN;");
        for id in &ids {
            for s in
                provision_sql_repeatable(&login, id).map_err(|e| fail(&format!("error: {e}")))?
            {
                println!("{s};");
            }
        }
        // Reads between modules (D99 Decision 17): the grant of each declared import, guarded by
        // the view's existence. It does not revoke what is no longer declared: the command
        // without --dry-run does.
        o.build
            .check_links()
            .map_err(|e| fail(&format!("error: {e}")))?;
        let links = o.build.links().map_err(|e| fail(&format!("error: {e}")))?;
        let plan = links
            .plan(&login)
            .map_err(|e| fail(&format!("error: {e}")))?;
        let grants = obop_storage::modlink::sync_sql_repeatable(&plan);
        if !grants.is_empty() {
            println!(
                "-- Reads between modules: SELECT on each declared import, once the exporting module's steps have made the view."
            );
        }
        for s in grants {
            println!("{s};");
        }
        // D99 Decision 18: the reads of a module's own typed models are made by obop, from the
        // catalogue of typed tables, which a script that connects to nothing cannot read.
        for m in plan.modules.iter().filter(|m| !m.reads.is_empty()) {
            for r in &m.reads {
                println!(
                    "-- Module {}: reads the typed table of its model {} ({}). `obop modules sql provision` and `obop migrate run` make the view {}.{} and grant SELECT on those columns to {}, once the model is on the typed layout; this script does not.",
                    m.module,
                    r.model,
                    r.columns.join(", "),
                    m.schema,
                    r.view,
                    m.group
                );
            }
        }
        println!("COMMIT;");
        return Ok(());
    }
    let Some(url) = o.db.as_deref() else {
        return Err(fail(
            "error: give the address of the database as its owner role with --db URL",
        ));
    };
    if !(url.starts_with("postgres://") || url.starts_with("postgresql://")) {
        return Err(fail(
            "error: module SQL needs PostgreSQL: --db must be a postgres:// address",
        ));
    }
    o.build
        .check_links()
        .map_err(|e| fail(&format!("error: {e}")))?;
    let links = o.build.links().map_err(|e| fail(&format!("error: {e}")))?;
    let lines = provision_linked(url, &login, &ids, Some(&links))
        .map_err(|e| fail(&format!("error: {e}")))?;
    for l in lines {
        println!("{l}");
    }
    println!(
        "done: the login role {login} reaches the schemas of these modules only; put its address in OBOP_MODULE_DATABASE_URL"
    );
    Ok(())
}

fn modules_list(o: &Opts) -> Exit {
    let app = open_app(&Opts {
        demo: false,
        ..clone_opts(o)
    })?;
    let core = obop_types::CORE_VERSION;
    println!(
        "{:<16} {:<10} {:<20} {:<12} {:<12} NAME",
        "ID", "VERSION", "LICENSE", "NEEDS CORE", "SOURCE"
    );
    for p in app.installer.list() {
        let req = if p.meta.requires_core.is_empty() {
            "*"
        } else {
            &p.meta.requires_core
        };
        let ok = obop_pkg::semver::Req::parse(req)
            .ok()
            .zip(obop_pkg::semver::Version::parse(core).ok())
            .is_none_or(|(r, v)| r.matches(&v));
        println!(
            "{:<16} {:<10} {:<20} {:<12} {:<12} {}{}",
            p.id,
            p.version,
            if p.meta.license.is_empty() {
                "-"
            } else {
                &p.meta.license
            },
            req,
            // A module of a customer's own crate is compiled in like a built-in one, and says so
            // (D98 Decision 5); every other module shows its source as before.
            if p.meta.origin == obop_registry::Origin::Customer {
                "customer"
            } else {
                &p.source
            },
            p.name,
            if ok { "" } else { "  (needs another core)" }
        );
    }
    println!("core {core}");
    Ok(())
}

fn modules_tree(o: &Opts, id: Option<&str>) -> Exit {
    let app = open_app(&Opts {
        demo: false,
        ..clone_opts(o)
    })?;
    print!("{}", app.installer.tree(id).map_err(|e| fail(&e))?);
    Ok(())
}

/// `obop modules plan FILE|ID`: the install plan, nothing installed. A target that is a file on
/// disk is an upload; anything else is a marketplace id.
fn modules_plan(o: &Opts, target: &str) -> Exit {
    let app = open_app(&Opts {
        demo: false,
        ..clone_opts(o)
    })?;
    let (text, ok) = if std::path::Path::new(target).is_file() {
        let manifest =
            obop_pkg::files::read_package(std::path::Path::new(target)).map_err(|e| fail(&e))?;
        app.installer
            .plan_text(obop_pkg::installer::Request::Manifest(&manifest))
    } else {
        app.installer
            .plan_text(obop_pkg::installer::Request::Market(target))
    }
    .map_err(|e| fail(&e))?;
    print!("{text}");
    if ok { Ok(()) } else { Err(ExitCode::FAILURE) }
}

fn modules_market(o: &Opts) -> Exit {
    let app = open_app(&Opts {
        demo: false,
        ..clone_opts(o)
    })?;
    let items = app.market.list().map_err(|e| fail(&e))?;
    for l in items {
        println!("{:<14} {:<10} {}", l.id, l.version, l.description);
    }
    Ok(())
}

fn modules_install(o: &Opts, file: Option<&str>, market_id: Option<&str>) -> Exit {
    let app = open_app(&Opts {
        demo: false,
        ..clone_opts(o)
    })?;
    let by = "operator";
    let r = match (file, market_id) {
        (Some(f), _) => app.installer.install_outcome(
            &obop_pkg::files::read_package(std::path::Path::new(f)).map_err(|e| fail(&e))?,
            "upload",
            by,
        ),
        (_, Some(id)) => app.installer.install_from_marketplace_outcome(id, by),
        _ => unreachable!(),
    };
    let o = r.map_err(|e| fail(&e))?;
    for (p, action) in o.applied.iter().filter(|(p, _)| p.id != o.root.id) {
        println!("{} {} {} (dependency)", action.as_str(), p.id, p.version);
    }
    let p = &o.root;
    println!(
        "installed {} {} (models: {}; groups: {})",
        p.id,
        p.version,
        p.models.join(", "),
        p.groups.join(", ")
    );
    for w in &o.warnings {
        println!("warning: {w}");
    }
    Ok(())
}

fn modules_uninstall(o: &Opts, id: &str) -> Exit {
    let app = open_app(&Opts {
        demo: false,
        ..clone_opts(o)
    })?;
    app.installer.uninstall(id).map_err(|e| fail(&e))?;
    println!("uninstalled {id}; its data stays in the database");
    Ok(())
}

fn modules_updates(o: &Opts) -> Exit {
    let app = open_app(&Opts {
        demo: false,
        ..clone_opts(o)
    })?;
    let ups = app.installer.updates();
    if ups.is_empty() {
        println!("every installed package is up to date");
    }
    for u in &ups {
        println!(
            "{:<16} {} -> {}  {}",
            u.id,
            u.installed,
            u.available,
            if u.ok { "can update" } else { "BLOCKED" }
        );
        for b in &u.blockers {
            println!("    {b}");
        }
        if let Some(first) = u.changelog.trim().lines().next() {
            println!("    notes: {first}");
        }
    }
    Ok(())
}

fn modules_update(o: &Opts, id: Option<&str>) -> Exit {
    let app = open_app(&Opts {
        demo: false,
        ..clone_opts(o)
    })?;
    let by = "operator";
    match id {
        Some(id) => {
            let out = app.installer.update_outcome(id, by).map_err(|e| fail(&e))?;
            for (p, action) in &out.applied {
                println!("{} {} {}", action.as_str(), p.id, p.version);
            }
            for w in &out.warnings {
                println!("warning: {w}");
            }
        }
        None => {
            let r = app.installer.update_all(by).map_err(|e| fail(&e))?;
            for (p, action) in &r.applied {
                println!("{} {} {}", action.as_str(), p.id, p.version);
            }
            for (id, why) in &r.skipped {
                println!("skipped {id}: {why}");
            }
            if r.applied.is_empty() && r.skipped.is_empty() {
                println!("every installed package is up to date");
            }
        }
    }
    Ok(())
}

fn modules_rollback(o: &Opts, id: &str) -> Exit {
    let app = open_app(&Opts {
        demo: false,
        ..clone_opts(o)
    })?;
    let p = app
        .installer
        .rollback(id, "operator")
        .map_err(|e| fail(&e))?;
    println!("rolled {} back to {}", p.id, p.version);
    Ok(())
}

fn sequences_backfill(o: &Opts, model: Option<&str>, field: Option<&str>) -> Exit {
    let app = open_app(&Opts {
        demo: false,
        ..clone_opts(o)
    })?;
    let done = app
        .dispatcher
        .backfill_sequences(&app.store, model, field)
        .map_err(|e| fail(&e))?;
    for (m, f, n) in &done {
        println!("{m}.{f}: numbered {n} record(s)");
    }
    if done.is_empty() {
        println!("no sequence field matches");
    }
    Ok(())
}

fn admin_create(o: &Opts, user: &str, groups: Option<&str>, all: bool) -> Exit {
    let app = open_app(&Opts {
        demo: false,
        ..clone_opts(o)
    })?;
    let groups = if all { app.all_groups() } else { csv(groups) };
    eprintln!("password for {user} (min 12 characters), then Enter:");
    let mut pw = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut pw)
        .map_err(|e| fail(&e.to_string()))?;
    // The lock of the set-up page, so the two cannot both make a first account, and a line in the
    // security log (D96).
    Auth::new(app.store.backend())
        .create_user_from_cli(user, pw.trim_end_matches(['\r', '\n']), &groups)
        .map_err(|e| fail(&e))?;
    println!(
        "created {user} with groups: {}",
        if groups.is_empty() {
            "(none)".into()
        } else {
            groups.join(", ")
        }
    );
    Ok(())
}

/// `obop service-key hash` (D102): read a key from standard input and print the line that
/// `service_key.import` takes. The key is never printed, stored or sent anywhere; no database is
/// opened. A key that is too short or too dull is refused, which is the check a bare hash cannot
/// have.
fn service_key_hash() -> Exit {
    use std::io::IsTerminal;
    let line = service_key_line(&mut std::io::stdin().lock(), std::io::stdin().is_terminal())
        .map_err(|e| fail(&e))?;
    println!("{line}");
    Ok(())
}

/// The line `obop service-key hash` prints for the key on the first line of `input`. A key typed
/// at a terminal would be echoed on the screen and stay in its scrollback, which is what this tool
/// exists to avoid, so a terminal is refused: the key is piped in.
pub(crate) fn service_key_line(
    input: &mut impl std::io::BufRead,
    is_terminal: bool,
) -> Result<String, String> {
    if is_terminal {
        return Err(concat!(
            "the key is read from standard input and is not typed at a terminal, where it would be ",
            "shown and kept in the scrollback; pipe it in, for example ",
            "`printf '%s\n' \"$OLD_KEY\" | obop service-key hash`"
        )
        .into());
    }
    let mut key = String::new();
    input.read_line(&mut key).map_err(|e| e.to_string())?;
    obop_auth::service::hash_key_for_import(&key)
}

/// `obop admin reset-mfa USER`: the operator's way back in when a user lost both the device and
/// the recovery codes. Needs direct database access, which is the proof of authority.
fn admin_reset_mfa(o: &Opts, user: &str) -> Exit {
    let app = open_app(&Opts {
        demo: false,
        ..clone_opts(o)
    })?;
    Auth::new(app.store.backend())
        .operator_reset_mfa(user)
        .map_err(|e| fail(&e))?;
    println!(
        "two-factor removed for {user}; their sessions are revoked; the reset is in the security log"
    );
    Ok(())
}

fn clone_opts(o: &Opts) -> Opts {
    Opts {
        db: o.db.clone(),
        token: o.token.clone(),
        demo: o.demo,
        dev_auth: o.dev_auth,
        public_site: o.public_site,
        trust_proxy: o.trust_proxy,
        admin_prefix: o.admin_prefix.clone(),
        build: o.build.clone(),
    }
}

fn agent_token(o: &Opts, user: &str, scopes: Option<&str>, label: Option<&str>) -> Exit {
    let app = open_app(&Opts {
        demo: false,
        ..clone_opts(o)
    })?;
    let auth = Auth::new(app.store.backend());
    let owner = auth
        .try_principal(user)
        .map_err(|e| fail(&format!("cannot read the user {user}: {e}")))?
        .ok_or_else(|| fail(&format!("no user {user}")))?;
    let t = auth
        .issue_agent_token_by_operator(
            &owner,
            &csv(scopes),
            label.unwrap_or("agent"),
            &app.dispatcher.known_groups(),
        )
        .map_err(|e| fail(&e))?;
    println!("{t}");
    eprintln!("shown once; store it like a password");
    Ok(())
}

/// `obop import-map search --source-system S --source-table T --source-id ID [--model M]`: the
/// record(s) a source key became, as the JSON of `import_map.search`.
fn import_map_search(
    o: &Opts,
    (system, table, id): (Option<&str>, Option<&str>, Option<&str>),
    model: Option<&str>,
) -> Exit {
    let (Some(system), Some(table), Some(id)) = (system, table, id) else {
        return Err(fail(
            "usage: obop import-map search --source-system S --source-table T --source-id ID [--model M]",
        ));
    };
    let mut kv = vec![
        format!("source_system={system}"),
        format!("source_table={table}"),
        format!("source_id={id}"),
    ];
    if let Some(m) = model {
        kv.push(format!("model={m}"));
    }
    let kv: Vec<&str> = kv.iter().map(String::as_str).collect();
    call(o, "import_map", "search", &kv)
}

fn commands(o: &Opts) -> Exit {
    let app = open_app(o)?;
    let p = principal(&app, o)?;
    for c in app.dispatcher.catalog(Surface::Cli, &p) {
        let note = if c.needs_approval {
            "  [needs approval for agents]"
        } else {
            ""
        };
        println!("{:<24} {}{note}", c.id, c.description);
    }
    Ok(())
}

fn call(o: &Opts, model: &str, command: &str, kv: &[&str]) -> Exit {
    let (value, denied) = call_json(o, model, command, kv)?;
    println!("{}", serde_json::to_string_pretty(&value).unwrap());
    if !denied.is_empty() {
        println!("withheld: {}", denied.join(", "));
    }
    Ok(())
}

/// The kind `obop call` types a `field=value` by: the field in the caller's metadata, else (a
/// model with typed commands only, such as `bank_matching`, has no `list` and so is not in the
/// metadata) the field as its module registered it (Q9). Anything unknown is text.
fn cli_kind(
    d: &obop_commands::Dispatcher,
    meta: &[obop_commands::ModuleInfo],
    model: &str,
    field: &str,
) -> &'static str {
    meta.iter()
        .flat_map(|m| &m.models)
        .find(|m| m.name == model)
        .and_then(|m| m.fields.iter().find(|f| f.name == field))
        .map(|f| f.kind)
        .or_else(|| {
            d.model_fields(model)?
                .into_iter()
                .find(|f| f.name == field)
                .map(|f| f.kind.name())
        })
        .unwrap_or("text")
}

/// `obop call`: the answer as JSON and the names of the fields withheld from it.
fn call_json(
    o: &Opts,
    model: &str,
    command: &str,
    kv: &[&str],
) -> Result<(serde_json::Value, Vec<String>), ExitCode> {
    let app = open_app_for_calls(o)?;
    let p = principal(&app, o)?;
    call_in(&app, &p, model, command, kv)
}

/// `obop call MODEL search [k=v...] --all` (D78 Decision 12): every row that matches, one JSON
/// object per line, read page by page by the cursor with the row rules of every page, and a last
/// line that says how many rows there were and what was withheld (`{"_stream_end": N, "denied":
/// [..]}`, plus `"next_since"` for an `updated_since` read: the watermark to start the next one
/// from). `limit` is the size of a page (1 to 5000, default 1000); the order is the id unless an
/// order is given. A page that fails ends the command with its error on stderr and a non-zero
/// exit, and no last line: output without `_stream_end` is incomplete (REST says the same in a
/// `_stream_error` line that carries a `resume` cursor; the command line leaves the cursor out).
fn call_all(o: &Opts, model: &str, kv: &[&str]) -> Exit {
    let read = read_all(o, model, kv, &mut |row| {
        println!("{}", serde_json::to_string(row).unwrap());
    })?;
    let mut end = serde_json::json!({"_stream_end": read.sent, "denied": read.denied});
    if let (Some(t), Some(m)) = (read.next_since, end.as_object_mut()) {
        m.insert("next_since".into(), serde_json::json!(t));
    }
    println!("{end}");
    Ok(())
}

/// What `read_all` read.
struct Read {
    /// How many rows were handed over.
    sent: usize,
    /// The fields withheld from the caller on any page, each once.
    denied: Vec<String>,
    /// The watermark of an `updated_since` read, from its last page.
    next_since: Option<String>,
}

/// Every row of `search` over `kv`, page by page by the cursor, each handed to `each` as it is
/// read, and what was read. A page is a full call: the row rules run on every page.
fn read_all(
    o: &Opts,
    model: &str,
    kv: &[&str],
    each: &mut dyn FnMut(&serde_json::Value),
) -> Result<Read, ExitCode> {
    let app = open_app_for_calls(o)?;
    let p = principal(&app, o)?;
    let mut base: Vec<String> = kv
        .iter()
        .filter(|a| {
            !["after=", "offset=", "total=", "aggregate="]
                .iter()
                .any(|k| a.starts_with(k))
        })
        .map(|a| a.to_string())
        .collect();
    let has = |base: &[String], k: &str| base.iter().any(|a| a.starts_with(k));
    if !has(&base, "limit=") {
        base.push("limit=1000".into());
    }
    if !has(&base, "order=") && !has(&base, "updated_since=") {
        base.push("order=[{\"field\":\"id\"}]".into());
    }
    base.push("total=none".into());
    let mut after: Option<String> = None;
    let mut sent = 0usize;
    let mut denied: Vec<String> = Vec::new();
    loop {
        let mut args = base.clone();
        if let Some(a) = &after {
            args.push(format!("after={a}"));
        }
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let (value, page_denied) = call_in(&app, &p, model, "search", &refs)?;
        for d in page_denied {
            if !denied.contains(&d) {
                denied.push(d);
            }
        }
        for row in value["rows"].as_array().into_iter().flatten() {
            each(row);
            sent += 1;
        }
        match value["next"].as_str() {
            Some(n) => after = Some(n.to_string()),
            None => {
                return Ok(Read {
                    sent,
                    denied,
                    next_since: value["next_since"].as_str().map(String::from),
                });
            }
        }
    }
}

/// A command-line value as the JSON type its field's kind takes: a number or money field an
/// integer, a bool field a boolean, a `json` field any JSON value (`'{"a":1}'`, `'"text"'`), a
/// `text_list` field a JSON array (`'["a","b"]'`). A value that does not parse stays a string, and
/// the command's own check refuses it where the kind takes no string (a `text_list`); a `json`
/// field takes a bare word as the JSON string it is, so a text is quoted only to be unambiguous.
fn cli_value(kind: &str, v: &str) -> Value {
    let typed = match kind {
        "number" | "money" => v.parse().map(Value::Int).ok(),
        "bool" => v.parse().map(Value::Bool).ok(),
        "json" => serde_json::from_str(v).ok().map(|j| Value::from_json(&j)),
        "text_list" => serde_json::from_str::<serde_json::Value>(v)
            .ok()
            .filter(serde_json::Value::is_array)
            .map(|j| Value::from_json(&j)),
        _ => None,
    };
    typed.unwrap_or_else(|| Value::text(v))
}

/// One call of `obop call` against an app that is already open.
fn call_in(
    app: &App,
    p: &Principal,
    model: &str,
    command: &str,
    kv: &[&str],
) -> Result<(serde_json::Value, Vec<String>), ExitCode> {
    let id = names::from_cli(&[model, command]).ok_or(ExitCode::from(2))?;
    // Command-line values are all text; give number, money and bool fields their JSON types so
    // typed fields (D47) validate the same way as over REST. Anything else stays a string.
    let meta = app.dispatcher.meta(Surface::Cli, p);
    let kind_of = |field: &str| cli_kind(&app.dispatcher, &meta, model, field);
    let input = Value::Map(
        kv.iter()
            .filter_map(|p| p.split_once('='))
            .map(|(k, v)| {
                // `list` and `search` options (D49): limit=5 offset=10 filter='[{...}]' order='[...]'.
                if matches!(command, "list" | "search") {
                    match k {
                        "limit" | "offset" => {
                            if let Ok(n) = v.parse() {
                                return (k.to_string(), Value::Int(n));
                            }
                        }
                        "filter" | "order" | "aggregate" => {
                            if let Ok(j) = serde_json::from_str(v) {
                                return (k.to_string(), Value::from_json(&j));
                            }
                        }
                        _ => {}
                    }
                }
                (k.to_string(), cli_value(kind_of(k), v))
            })
            .collect(),
    );
    dispatch_call(app, p, &id, &input).map_err(|(line, status)| {
        eprintln!("{line}");
        ExitCode::from(status)
    })
}

/// The call of `obop call`: the answer and the names of the fields withheld from it, or the line
/// and the exit status to print. The call is one request, with the scope the HTTP server opens for
/// a handler, so that the guard holds and a failure can say what the call changed (D74).
fn dispatch_call(
    app: &App,
    p: &Principal,
    id: &str,
    input: &Value,
) -> Result<(serde_json::Value, Vec<String>), (String, u8)> {
    let (result, seen) = errors::requested(|| {
        app.dispatcher
            .call(Surface::Cli, p, &mut Vault::new(), id, input)
    });
    match result {
        // A read that was refused and came back empty is not a complete answer either.
        Ok(r) => match errors::storage_outcome(&seen, false) {
            Some(c) => Err((format!("error: {}", c.cli), c.exit)),
            None => Ok((r.value.to_json(), r.denied.clone())),
        },
        // What the line says, and the exit status, are decided with the other surfaces' answers.
        Err(e) => Err(call_failure_line(&e, &seen)),
    }
}

fn is_loopback(addr: &str) -> bool {
    addr.rsplit_once(':')
        .is_some_and(|(host, _)| matches!(host, "127.0.0.1" | "localhost" | "[::1]"))
}

/// At the start of `obop serve` with no account: make a set-up code and print it with the two ways
/// to make the first administrator (D96). The code is printed here and nowhere else.
fn announce_setup(auth: &Auth) {
    const SHELL: &str = "From a shell: obop admin create NAME --all-groups";
    match auth.open_setup() {
        Ok(obop_auth::SetupOpened::Closed) => {}
        Ok(obop_auth::SetupOpened::Code(code)) => {
            eprintln!("Set-up code: {code}");
            eprintln!(
                "No users yet. Open this instance in a browser and enter the set-up code to create the first administrator. The code works once and for 60 minutes; restart the server to get a new one. {SHELL}"
            );
        }
        Ok(obop_auth::SetupOpened::NeedsSecretKey) => eprintln!(
            "No users yet, and OBOP_SECRET_KEY is not set, so the set-up page cannot create the first administrator: set it and restart the server to get a set-up code. {SHELL} (or try --dev-auth on localhost)"
        ),
        Err(e) => eprintln!(
            "could not tell whether any account exists ({e}); no set-up code was made. {SHELL}"
        ),
    }
}

/// Resolves when the process is told to stop: SIGTERM or SIGINT (Ctrl-C on Windows).
async fn told_to_stop() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut term) => {
                tokio::select! {
                    _ = term.recv() => {}
                    _ = tokio::signal::ctrl_c() => {}
                }
            }
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

fn report_shutdown(r: &obop_jobs::Shutdown) {
    eprintln!(
        "jobs: stopped: {} handler(s) finished while waiting, {} lease(s) given back, {} not given back",
        r.finished, r.released, r.left
    );
}

fn serve(o: &Opts, addr: Option<&str>, static_dir: Option<&str>, roles: Option<&str>) -> Exit {
    // The roles and the runner's settings are read before anything is opened, so that a typo
    // stops the start with nothing written (D100, J3).
    let roles = jobs_host::Roles::from_args_env(roles).map_err(|e| fail(&e))?;
    let job_settings = jobs_host::settings(&roles).map_err(|e| fail(&format!("error: {e}")))?;
    let addr = addr.unwrap_or("127.0.0.1:8080");
    // The fixed dev tokens are public knowledge: they never leave this machine.
    if o.dev_auth && !is_loopback(addr) {
        return Err(fail(&format!(
            "refusing to bind {addr} with --dev-auth: dev tokens are localhost-only"
        )));
    }
    // A bad OBOP_ALLOWED_ORIGINS stops the server here, before it listens (D68).
    let allowed = obop_http::cors::from_env().map_err(|e| fail(&format!("error: {e}")))?;
    if !allowed.is_empty() {
        eprintln!(
            "browser origins allowed for /api and /mcp: {}",
            allowed.join(", ")
        );
    }
    // So is a bad OBOP_EXTRA_PUBLIC_URLS (D107): a typo there would send a sign-in to the main
    // address instead of the one that was meant, so it is refused here and not at the first sign-in.
    let extra_addresses =
        obop_http::public_urls::from_env().map_err(|e| fail(&format!("error: {e}")))?;
    if !extra_addresses.is_empty() {
        eprintln!(
            "further public addresses of this instance: {}",
            extra_addresses.join(", ")
        );
    }
    // The settings of the backup timer are read and checked here too, before the database is
    // opened (and migrated): a typo in them stops the start with nothing written.
    let scheduler = backup_cli::scheduler_plan().map_err(|e| fail(&format!("error: {e}")))?;
    // So is a bad OBOP_DEFAULT_LANGUAGE, the language of the screens before sign-in.
    let default_language =
        obop_http::shell::from_env().map_err(|e| fail(&format!("error: {e}")))?;
    // So is OBOP_INDEX_BUILD (D78): `on` builds the declared and automatic indexes on a timer.
    let index_build =
        obop_ops::indexes::build_enabled_from(std::env::var("OBOP_INDEX_BUILD").ok().as_deref())
            .map_err(|e| fail(&format!("error: {e}")))?;
    let app = open_app(o)?;
    // The job store, and the scheduler and the workers when this process has those roles.
    let jobs_url = o.db.clone().unwrap_or_else(|| "sqlite://obop.db".into());
    let host = jobs_host::start(
        &app,
        &jobs_url,
        &roles,
        job_settings,
        ops::auto_migrate(app.store.backend_kind()),
    )
    .map_err(|e| fail(&e))?;
    if !roles.http {
        // No listener: the process waits to be told to stop, then drains.
        eprintln!(
            "obop is running with the roles {} (no HTTP server)",
            roles.describe()
        );
        let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
        rt.block_on(told_to_stop());
        if let Some(r) = host.shutdown() {
            report_shutdown(&r);
        }
        return Ok(());
    }
    // With `sign` installed and no OBOP_PUBLIC_URL the signer page may refuse every post behind
    // a TLS proxy (docs/ISSUES.md O29).
    if let Some(note) = app
        .dispatcher
        .sign_service()
        .and_then(|s| s.start_up_note())
    {
        eprintln!("{note}");
    }
    let auth = authenticator(&app, o);
    // No code where the routes are off (`--dev-auth`, or a set-up that could not be turned on).
    if auth.setup().is_some() {
        announce_setup(&Auth::new(app.store.backend()));
    }
    // The agent tokens of accounts bound to Microsoft end within 90 days (N18); a binding made by
    // an older build left them without an end. A store that refuses this stops the start, as a
    // token that should end is not left working on a guess.
    if !o.dev_auth {
        let n = Auth::new(app.store.backend())
            .end_agent_tokens_of_bound_accounts()
            .map_err(|e| fail(&format!("cannot read the agent tokens: {e}")))?;
        if n > 0 {
            eprintln!(
                "{n} agent token(s) of accounts bound to Microsoft now end within 90 days (N18)"
            );
        }
    }
    let state = obop_http::HttpState::from_env(app.dispatcher.clone(), auth);
    // The connectors first: a tree's upstream service calls out through their egress gates (D102
    // Decision 18), and `set_route_trees` takes them from here.
    state.set_connectors(app.connectors.clone());
    // The route trees a build declared (D102 R1): a mistake in one stops the start.
    let trees = app.route_trees();
    if !trees.is_empty() {
        let n = trees.len();
        state
            .set_route_trees(trees)
            .map_err(|e| fail(&format!("error: {e}")))?;
        eprintln!(
            "module route trees: {n} (under {})",
            state.route_tree_paths().join(" ")
        );
    }
    state.set_payments(app.payments.clone());
    match obop_blob_gdrive::DriveBrowser::from_env() {
        Ok(env) => {
            let from_env = env.is_some();
            state.set_drive(std::sync::Arc::new(drive_source::Source::new(
                app.connectors.clone(),
                env,
            )));
            if from_env {
                eprintln!("Google Drive browser: on (OBOP_GDRIVE_BROWSE_REFRESH_TOKEN is set)");
            }
        }
        Err(e) => return Err(fail(&format!("error: {e}"))),
    }
    state.set_trust_proxy(o.trust_proxy);
    // The open routes a build declared (D102 R4, Q148): say which are not limited, and which have a
    // limit that cannot count, because the server does not run behind a proxy it trusts or has no
    // secret key from the environment.
    for line in state.open_routes().iter().filter_map(|o| o.start_line()) {
        eprintln!("{line}");
    }
    // The counts of the routes (D102 Decision 17: 28 days after their day, and the count of an
    // address of an open limit after its day) are removed: at start, then every hour.
    if state.sweep_route_counters().is_some() {
        let state = state.clone();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(std::time::Duration::from_secs(3600));
                state.sweep_route_counters();
            }
        });
    }
    state.set_back_office_path(if o.public_site { &o.admin_prefix } else { "/" });
    state.set_default_language(default_language);
    if let Some(l) = default_language {
        eprintln!(
            "default language of the sign-in screens: {l} (OBOP_DEFAULT_LANGUAGE){}",
            if static_dir.is_some() {
                ""
            } else {
                "; no --static directory, so no back office is served here"
            }
        );
    }
    // /metrics is closed unless OBOP_METRICS_TOKEN is set or the server listens on loopback (D67).
    let metrics =
        obop_http::ops::MetricsAccess::from_env(is_loopback(addr)).map_err(|e| fail(&e))?;
    eprintln!(
        "/metrics: {}",
        match &metrics {
            obop_http::ops::MetricsAccess::Disabled => "off (set OBOP_METRICS_TOKEN to open it)",
            obop_http::ops::MetricsAccess::Loopback => "open to direct loopback callers",
            obop_http::ops::MetricsAccess::Token(_) =>
                "open with the bearer token OBOP_METRICS_TOKEN",
        }
    );
    state.set_metrics_access(metrics);
    // On PostgreSQL the WAL archiver's lag and failures are metrics too (D73).
    if app.store.backend_kind() == "postgres" {
        let url = o.db.clone().unwrap_or_else(|| "sqlite://obop.db".into());
        state.set_server_info(Arc::new(obop_ops::pgadmin::Reconnecting::new(&url)));
    }
    app.connectors.start();
    app.mail.start();
    // A private trip keeps no route (docs/spec/mobile.md 5.6): those stored before that rule lose
    // it, once per database (recorded in the migration ledger as `mileage/0001`, U81).
    match mileage::drop_private_routes_once(&app.store) {
        Ok(None | Some(0)) => {}
        Ok(Some(n)) => eprintln!("mileage: removed the route of {n} private trips"),
        Err(e) => eprintln!("mileage: the routes of private trips were not removed: {e}"),
    }
    // Scheduled backups with an off-host copy and retention, when OBOP_BACKUP_SCHEDULE is set.
    // The module pool it needs is opened only when a schedule is set.
    let scheduled_modules = if scheduler.is_some() {
        o.build
            .module_backup(app.store.backend_kind(), Some(&*app.store.backend()))
            .map_err(|e| fail(&format!("error: {e}")))?
    } else {
        None
    };
    backup_cli::start_scheduler(
        scheduler,
        app.store.backend(),
        app.store.blobs(),
        scheduled_modules,
    );
    // The indexes the models want, at start and every 30 s, when OBOP_INDEX_BUILD=on (default
    // off). A role that does not own the records table is told `needs_owner` and the worker ends.
    if index_build {
        let d = app.dispatcher.clone();
        obop_ops::indexes::spawn_worker(
            app.store.backend(),
            std::sync::Arc::new(move || d.desired_indexes()),
        );
    }
    // Uploads that no record ever claimed, and bytes without metadata, are removed after a day.
    let blobs = app.store.blobs();
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(std::time::Duration::from_secs(3600));
            if let Err(e) = blobs.gc(24 * 3600) {
                eprintln!("blob housekeeping: {e}");
            }
        }
    });
    let router = if o.public_site {
        if !obop_http::public::admin_prefix_ok(&o.admin_prefix) {
            return Err(fail(&format!(
                "--admin-prefix {:?} must be one path segment such as /admin (lowercase letters, digits, - and _)",
                o.admin_prefix
            )));
        }
        // The browser comes back from Microsoft to the back office, which is not at `/` here.
        state.set_sso_return_prefix(&o.admin_prefix);
        let site = Arc::new(
            obop_site::Site::new(
                obop_commands::PublicApi::new(app.dispatcher.clone(), app.store.clone()),
                obop_site::Config {
                    admin_prefix: Some(o.admin_prefix.clone()),
                    ..obop_site::Config::from_env()
                },
            )
            .with_payments(app.payments.clone()),
        );
        if !site.has_public_models() {
            eprintln!(
                "the public site is on but no public content is installed yet: obop modules install-from website, install-from ecommerce, then obop site seed"
            );
        }
        eprintln!(
            "public site at http://{addr}/ ; backoffice at http://{addr}{}/",
            o.admin_prefix
        );
        obop_http::public::router(
            state,
            static_dir,
            site,
            obop_http::public::PublicConfig {
                admin_prefix: o.admin_prefix.clone(),
                trust_proxy: o.trust_proxy,
            },
        )
    } else {
        obop_http::router(state, static_dir)
    };
    eprintln!(
        "obop listening on http://{addr}{}",
        if o.dev_auth {
            " (dev tokens: dev-admin, dev-agent, dev-sales)"
        } else {
            ""
        }
    );
    let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
    if !host.has_runner() {
        return rt
            .block_on(obop_http::serve(addr, router))
            .map_err(|e| fail(&format!("error: {e}")));
    }
    // With a runner the process stops in order (D100, Decision 9): on SIGTERM the workers stop
    // claiming and finish their jobs or give the leases back, while the server keeps answering;
    // only then does the process end.
    let host = Arc::new(host);
    let result = rt.block_on(async {
        let server = obop_http::serve(addr, router);
        tokio::pin!(server);
        tokio::select! {
            r = &mut server => r,
            () = async {
                told_to_stop().await;
                eprintln!("obop: told to stop; draining the job runner");
                let h = host.clone();
                if let Ok(Some(r)) = tokio::task::spawn_blocking(move || h.shutdown()).await {
                    report_shutdown(&r);
                }
            } => Ok(()),
        }
    });
    result.map_err(|e| fail(&format!("error: {e}")))
}

/// `obop connectors purge`: retention for flow logs, runs and expired webhook and OAuth entries.
fn connectors_purge(o: &Opts) -> Exit {
    let app = open_app(o)?;
    let (logs, runs, other) = app
        .connectors
        .purge(obop_connectors::util::now())
        .map_err(|e| {
            fail(&format!(
                "the retention run stopped, nothing more was removed: {e}"
            ))
        })?;
    println!("removed {logs} flow log rows, {runs} runs and {other} expired entries");
    Ok(())
}

/// `obop site seed`: an invented demo shop and blog in an empty instance.
fn site_seed(o: &Opts) -> Exit {
    let app = open_app(o)?;
    let summary = obop_site::seed::seed(&app.store, &app.dispatcher).map_err(|e| fail(&e))?;
    for line in summary.0 {
        println!("created {line}");
    }
    println!(
        "serve it with: obop serve --public-site --static web/apps/backoffice/dist\n\
         (build the backoffice for /admin/ first: cd web/apps/backoffice && OBOP_ADMIN_BASE=/admin/ vp build)"
    );
    Ok(())
}

/// The instance settings as stored, for a command that writes them back. A read the store
/// refused, and text that is not an object, are errors: both read as "no settings" and the write
/// that followed replaced the theme, the app order and the security policy with one key.
fn instance_settings(app: &App) -> Result<serde_json::Map<String, serde_json::Value>, ExitCode> {
    let text = app.installer.try_settings().map_err(|e| fail(&e))?;
    match serde_json::from_str::<serde_json::Value>(&text) {
        Ok(serde_json::Value::Object(m)) => Ok(m),
        _ => Err(fail(
            "the stored instance settings are not a JSON object; nothing was changed",
        )),
    }
}

/// The `site` object of the instance settings, as stored.
fn site_settings(app: &App) -> Result<serde_json::Map<String, serde_json::Value>, ExitCode> {
    Ok(instance_settings(app)?
        .get("site")
        .and_then(|s| s.as_object().cloned())
        .unwrap_or_default())
}

fn site_show(o: &Opts) -> Exit {
    let app = open_app(o)?;
    let set = site_settings(&app)?;
    for (key, help) in obop_site::settings::KEYS {
        match set.get(*key) {
            Some(v) => println!("{key} = {v}"),
            None => println!("{key} (not set)  {help}"),
        }
    }
    Ok(())
}

/// `obop site set KEY VALUE`: validate and store one site setting.
fn site_set(o: &Opts, key: &str, value: &str) -> Exit {
    let value = obop_site::settings::parse_value(key, value).map_err(|e| fail(&e))?;
    let app = open_app(o)?;
    site_set_in(&app, key, value)
}

fn site_set_in(app: &App, key: &str, value: serde_json::Value) -> Exit {
    let mut all = instance_settings(app)?;
    let mut site = all
        .get("site")
        .and_then(|s| s.as_object().cloned())
        .unwrap_or_default();
    site.insert(key.to_string(), value);
    all.insert("site".into(), serde_json::Value::Object(site));
    app.installer
        .set_settings(&serde_json::Value::Object(all).to_string())
        .map_err(|e| fail(&e))?;
    println!("site.{key} set");
    Ok(())
}

/// Build the provisioner named on the command line. Sliplane settings come from the
/// environment so no secret appears in the process list.
pub(crate) fn make_provisioner(
    kind: &str,
    instance_static: Option<&str>,
) -> Result<Arc<dyn obop_platform::provision::Provisioner>, String> {
    use obop_platform::{provision, sliplane};
    let env = |k: &str| std::env::var(k).map_err(|_| format!("{k} is not set"));
    match kind {
        "fake" => {
            let f = provision::Fake::default();
            // Knobs for the end-to-end tests: a slow upgrade shows its progress, a failing one
            // shows the rollback.
            if let Some(ms) = std::env::var("OBOP_FAKE_UPGRADE_DELAY_MS")
                .ok()
                .and_then(|v| v.trim().parse::<u64>().ok())
            {
                *f.upgrade_delay.lock().unwrap() = std::time::Duration::from_millis(ms);
            }
            if let Ok(img) = std::env::var("OBOP_FAKE_UPGRADE_FAIL_IMAGE") {
                *f.upgrade_fail_image.lock().unwrap() = Some(img);
            }
            Ok(Arc::new(f))
        }
        "local" => {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let dir = std::env::var("OBOP_DATA_DIR").unwrap_or_else(|_| "obop-instances".into());
            Ok(Arc::new(provision::Local::new(
                exe,
                dir.into(),
                instance_static.map(String::from),
            )))
        }
        "sliplane" => {
            let source = match (std::env::var("OBOP_IMAGE"), std::env::var("OBOP_REPO")) {
                (Ok(i), _) => sliplane::Source::Image(i),
                (_, Ok(url)) => sliplane::Source::Repo {
                    url,
                    branch: std::env::var("OBOP_BRANCH").unwrap_or_else(|_| "main".into()),
                },
                _ => return Err("set OBOP_IMAGE or OBOP_REPO".into()),
            };
            let cfg = sliplane::Config {
                account: env("SLIPLANE_ACCOUNT")?,
                project_id: env("OBOP_SLIPLANE_PROJECT")?,
                server_id: env("OBOP_SLIPLANE_SERVER")?,
                source,
                marketplace_url: std::env::var("OBOP_MARKETPLACE_URL").ok(),
                backup_dir: std::env::var("OBOP_INSTANCE_BACKUP_DIR")
                    .ok()
                    .filter(|d| !d.trim().is_empty()),
                poll: sliplane::Config::DEFAULT_POLL,
                timeout: sliplane::Config::DEFAULT_TIMEOUT,
                check_reachable: true,
                // A private image needs a registry credential made with `sliplane credentials`.
                registry_credential: std::env::var("OBOP_REGISTRY_CREDENTIAL")
                    .ok()
                    .filter(|c| !c.trim().is_empty()),
                settle: std::time::Duration::from_secs(
                    std::env::var("OBOP_UPGRADE_SETTLE_SECS")
                        .ok()
                        .and_then(|v| v.trim().parse().ok())
                        .unwrap_or(30),
                ),
                instance_domain: std::env::var("OBOP_INSTANCE_DOMAIN")
                    .ok()
                    .filter(|d| !d.trim().is_empty()),
            };
            let cell = sliplane::PgCell {
                admin_url: env("OBOP_CELL_ADMIN_URL")?,
                instance_host: std::env::var("OBOP_CELL_INSTANCE_HOST").ok(),
            };
            Ok(Arc::new(sliplane::Sliplane::new(
                cfg,
                Arc::new(sliplane::Cli),
                Arc::new(cell),
            )))
        }
        other => Err(format!("unknown provisioner {other}")),
    }
}

fn platform_serve(
    o: &Opts,
    addr: Option<&str>,
    static_dir: Option<&str>,
    provisioner: Option<&str>,
    instance_static: Option<&str>,
) -> Exit {
    let addr = addr.unwrap_or("127.0.0.1:8090");
    let url =
        o.db.clone()
            .unwrap_or_else(|| "sqlite://obop-platform.db".into());
    let backend =
        obop_storage::open(&url).map_err(|e| fail(&format!("cannot open database: {e}")))?;
    ops::guard_database(&backend, &url)?;
    let prov =
        make_provisioner(provisioner.unwrap_or("local"), instance_static).map_err(|e| fail(&e))?;
    let auth = Arc::new(Auth::new(backend.clone()));
    let platform = obop_platform::Platform::new(auth.clone(), backend.clone(), prov);
    // The address of a client (for the limit on sign-ups) is the one the proxy in front of this
    // process names, when the operator says there is one. Set before the start lines are
    // printed, which say what the limit counts.
    platform.set_trust_proxy(o.trust_proxy);
    // Stripe and the llmproxy (D110): both optional, a half-given setting stops the start, and
    // so does an AI proxy without Stripe on an address other than this machine's.
    platform.configure_from_env(addr).map_err(|e| fail(&e))?;
    // The address instances are told to reach this control plane at (their update token and
    // OBOP_UPDATE_URL, D63).
    if let Some(u) = std::env::var("OBOP_CONTROL_URL")
        .ok()
        .or_else(|| std::env::var("OBOP_PUBLIC_URL").ok())
    {
        platform.set_public_url(&u);
    }
    // The public forum (/community) and status page (/status), with their background checker.
    let community =
        obop_community::Community::open(obop_community::Config::from_env(), auth, backend.clone())
            .map_err(|e| fail(&format!("cannot open the community data: {e}")))?;
    let interval = std::env::var("OBOP_STATUS_INTERVAL_SECS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(60)
        .max(5);
    community.spawn_checker(
        status_probes(
            backend,
            addr,
            static_dir.is_some(),
            provisioner.unwrap_or("local"),
        ),
        std::time::Duration::from_secs(interval),
    );
    // /metrics of the control plane: the same rule as an instance (I6, D67).
    let metrics =
        obop_http::ops::MetricsAccess::from_env(is_loopback(addr)).map_err(|e| fail(&e))?;
    let router = obop_http::platform_router_with_metrics(
        Arc::new(obop_platform::Api(platform)),
        static_dir,
        metrics,
        obop_http::community::router(community),
    );
    eprintln!("obop platform listening on http://{addr}");
    let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
    rt.block_on(obop_http::serve(addr, router))
        .map_err(|e| fail(&format!("error: {e}")))
}

/// The status page's checks for `platform serve`: website (only when a static site is served),
/// control plane API, community, provisioning, the cell database (only when
/// `OBOP_CELL_ADMIN_URL` is set) and the customer instances.
fn status_probes(
    backend: Arc<dyn obop_storage::Backend>,
    addr: &str,
    has_static: bool,
    provisioner: &str,
) -> Vec<obop_community::status::Probe> {
    use obop_community::status::{self as st, UreqHttp};
    let mut probes = vec![
        st::probe_storage("api", backend.clone(), "status_probe_api"),
        st::probe_storage("community", backend.clone(), "community_probe"),
        st::probe_provisioning(provisioner.into(), Arc::new(st::sliplane_version)),
        st::probe_instances(backend, Arc::new(UreqHttp { hardened: true })),
    ];
    if has_static && let Some(port) = addr.rsplit(':').next().filter(|p| p.parse::<u16>().is_ok()) {
        probes.push(st::probe_website(
            format!("http://127.0.0.1:{port}/"),
            Arc::new(UreqHttp { hardened: false }),
        ));
    }
    if let Ok(url) = std::env::var("OBOP_CELL_ADMIN_URL") {
        probes.push(st::probe_celldb(url));
    }
    probes
}

/// Arguments of `obop status incident ...`.
struct IncidentArgs<'a> {
    id: Option<&'a str>,
    title: Option<&'a str>,
    impact: Option<&'a str>,
    status: Option<&'a str>,
    components: Option<&'a str>,
    message: Option<&'a str>,
}

/// `obop status incident create|update|resolve|list`: manage status-page incidents from the
/// command line, directly in the control plane's database.
fn status_incident(o: &Opts, verb: &str, a: &IncidentArgs) -> Exit {
    use obop_community::status::{Impact, IncStatus, Status};
    let url =
        o.db.clone()
            .unwrap_or_else(|| "sqlite://obop-platform.db".into());
    let backend =
        obop_storage::open(&url).map_err(|e| fail(&format!("cannot open database: {e}")))?;
    let st = Status::open(backend).map_err(|e| fail(&format!("cannot read status data: {e}")))?;
    let now = obop_community::util::now();
    let bad = |what: &str, v: &str| fail(&format!("invalid {what}: {v}"));
    let impact = match a.impact {
        Some(i) => {
            Some(Impact::parse(i).ok_or_else(|| bad("impact (none|minor|major|critical)", i))?)
        }
        None => None,
    };
    let status = match a.status {
        Some(s) => Some(
            IncStatus::parse(s)
                .ok_or_else(|| bad("status (investigating|identified|monitoring|resolved)", s))?,
        ),
        None => None,
    };
    let need_id = || -> Result<u64, ExitCode> {
        a.id.and_then(|i| i.parse().ok())
            .ok_or_else(|| fail("an incident id is required"))
    };
    let msg = a.message.unwrap_or("");
    match verb {
        "create" => {
            let title = a.title.ok_or_else(|| fail("--title is required"))?;
            let id = st
                .create_incident(
                    title,
                    impact.unwrap_or(Impact::Minor),
                    status.unwrap_or(IncStatus::Investigating),
                    &csv(a.components),
                    msg,
                    now,
                )
                .map_err(|e| fail(&format!("error: {e}")))?;
            println!("incident {id} created");
        }
        "update" => {
            let id = need_id()?;
            st.update_incident(id, status, impact, msg, now)
                .map_err(|e| fail(&format!("error: {e}")))?;
            println!("incident {id} updated");
        }
        "resolve" => {
            let id = need_id()?;
            st.resolve_incident(id, if msg.is_empty() { "Resolved." } else { msg }, now)
                .map_err(|e| fail(&format!("error: {e}")))?;
            println!("incident {id} resolved");
        }
        _ => {
            for i in st.incidents() {
                println!(
                    "{}\t{}\t{}\t{}\t{}",
                    i.id,
                    i.status.code(),
                    i.impact.code(),
                    i.components.join(","),
                    i.title
                );
            }
        }
    }
    Ok(())
}

fn mcp(o: &Opts) -> Exit {
    let app = open_app_for_calls(o)?;
    let p = principal(&app, o)?;
    obop_mcp::serve_stdio(&app.dispatcher, &p).map_err(|e| fail(&format!("error: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use http_body_util::BodyExt;
    use serde_json::{Value as J, json};
    use tower::ServiceExt;

    /// `obop call` gives a `json` field any JSON value and a `text_list` field an array, so the
    /// kinds of D104 can be written from the command line as they are over REST.
    #[test]
    fn cli_values_of_the_kinds_of_d104_are_json() {
        assert_eq!(
            cli_value("json", r#"{"a":[1,true,null]}"#),
            Value::from_json(&json!({"a": [1, true, null]}))
        );
        assert_eq!(cli_value("json", "5"), Value::Int(5));
        assert_eq!(cli_value("json", r#""x""#), Value::text("x"));
        assert_eq!(cli_value("json", "{broken"), Value::text("{broken"));
        assert_eq!(
            cli_value("text_list", r#"["a","b"]"#),
            Value::List(vec![Value::text("a"), Value::text("b")])
        );
        // Not an array: stays a string, which the command refuses for a `text_list`.
        assert_eq!(cli_value("text_list", "a,b"), Value::text("a,b"));
        assert_eq!(
            cli_value("text_list", r#"{"a":1}"#),
            Value::text(r#"{"a":1}"#)
        );
        // The kinds that were typed before are unchanged, and a numeric stays its text.
        assert_eq!(cli_value("number", "7"), Value::Int(7));
        assert_eq!(cli_value("bool", "true"), Value::Bool(true));
        assert_eq!(cli_value("numeric", "1.50"), Value::text("1.50"));
        assert_eq!(cli_value("text", "7"), Value::text("7"));
    }

    /// An app on a fresh in-memory database with real authentication (cheap hashing).
    fn real() -> (axum::Router, Arc<Auth>) {
        let app = App::new();
        app.seed_demo();
        let auth = Arc::new(Auth::with_test_params(app.store.backend()));
        auth.create_user("ada", "correct horse battery", &app.all_groups())
            .unwrap();
        auth.create_user(
            "sam",
            "another long password",
            &["base.user".to_string(), "crm.user".to_string()],
        )
        .unwrap();
        (
            obop_http::router(
                obop_http::HttpState::new(app.dispatcher.clone(), auth.clone()),
                None,
            ),
            auth,
        )
    }

    fn dev() -> axum::Router {
        let app = App::new();
        app.seed_demo();
        obop_http::router(
            obop_http::HttpState::new(app.dispatcher.clone(), Arc::new(DevAuth::new(&app))),
            None,
        )
    }

    async fn post(r: &axum::Router, token: Option<&str>, path: &str, body: J) -> (u16, J) {
        let mut req = Request::post(path).header("content-type", "application/json");
        if let Some(t) = token {
            req = req.header("authorization", format!("Bearer {t}"));
        }
        let resp = r
            .clone()
            .oneshot(req.body(Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
        let status = resp.status().as_u16();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap_or(J::Null))
    }

    async fn login(r: &axum::Router, user: &str, pw: &str) -> String {
        let (s, b) = post(
            r,
            None,
            "/api/auth/login",
            json!({"username": user, "password": pw}),
        )
        .await;
        assert_eq!(s, 200, "{b}");
        b["token"].as_str().unwrap().to_string()
    }

    #[tokio::test]
    async fn demo_records_get_their_sequence_numbers() {
        let r = dev();
        let (s, b) = post(&r, Some("dev-admin"), "/api/sale_order/list", json!({})).await;
        assert_eq!(s, 200, "{b}");
        let rows = b["value"].as_array().unwrap();
        assert!(!rows.is_empty());
        for row in rows {
            assert!(
                row["number"].as_str().is_some_and(|n| n.starts_with("SO-")),
                "a seeded order has no number: {row}"
            );
        }
    }

    #[tokio::test]
    async fn no_token_or_bad_login_is_rejected() {
        let (r, _) = real();
        assert_eq!(post(&r, None, "/api/party/list", json!({})).await.0, 401);
        assert_eq!(
            post(&r, Some("obop_forged"), "/api/party/list", json!({}))
                .await
                .0,
            401
        );
        assert_eq!(
            post(
                &r,
                None,
                "/api/auth/login",
                json!({"username": "ada", "password": "wrong"})
            )
            .await
            .0,
            401
        );
        // Dev tokens are not accepted by the real authenticator.
        assert_eq!(
            post(&r, Some("dev-admin"), "/api/party/list", json!({}))
                .await
                .0,
            401
        );
    }

    #[tokio::test]
    async fn human_signs_in_issues_agent_token_and_agent_is_masked() {
        let (r, _) = real();
        let human = login(&r, "ada", "correct horse battery").await;
        let (s, b) = post(&r, Some(&human), "/api/party/list", json!({})).await;
        assert_eq!(s, 200);
        assert_eq!(b["value"][0]["name"], "Ada Example");

        // Scopes must be groups the human holds.
        let (s, _) = post(
            &r,
            Some(&human),
            "/api/auth/agent-token",
            json!({"scopes": ["nonexistent.group"]}),
        )
        .await;
        assert_eq!(s, 400);
        let (s, b) = post(
            &r,
            Some(&human),
            "/api/auth/agent-token",
            json!({"scopes": ["base.user"], "label": "bot"}),
        )
        .await;
        assert_eq!(s, 200);
        let agent = b["token"].as_str().unwrap().to_string();

        let (_, b) = post(&r, Some(&agent), "/api/party/list", json!({})).await;
        assert!(b["value"][0]["name"].as_str().unwrap().starts_with("NAME_"));
        assert_eq!(b["denied"], json!(["party.tax_id"]));
        // The agent's scope is base.user only: sales is out of reach even though ada holds it.
        assert_eq!(
            post(&r, Some(&agent), "/api/sale_order/list", json!({}))
                .await
                .0,
            404
        );
        // An agent cannot mint tokens.
        assert_eq!(
            post(
                &r,
                Some(&agent),
                "/api/auth/agent-token",
                json!({"scopes": ["base.user"]})
            )
            .await
            .0,
            400
        );
    }

    #[tokio::test]
    async fn groups_limit_what_a_user_can_do() {
        let (r, _) = real();
        let sam = login(&r, "sam", "another long password").await;
        assert_eq!(
            post(&r, Some(&sam), "/api/lead/list", json!({})).await.0,
            200
        );
        assert_eq!(
            post(&r, Some(&sam), "/api/invoice/list", json!({})).await.0,
            404
        );
    }

    #[tokio::test]
    async fn dev_auth_agent_is_masked_and_approval_gated() {
        let r = dev();
        let (_, body) = post(&r, Some("dev-agent"), "/api/party/list", json!({})).await;
        let id = body["value"][0]["id"].as_str().unwrap().to_string();
        let (s, body) = post(&r, Some("dev-agent"), "/api/party/erase", json!({"id": id})).await;
        assert_eq!(s, 202);
        let plan = body["plan_id"].as_str().unwrap().to_string();
        assert_eq!(
            post(
                &r,
                Some("dev-agent"),
                &format!("/api/approve/{plan}"),
                json!({})
            )
            .await
            .0,
            404
        );
        assert_eq!(
            post(
                &r,
                Some("dev-admin"),
                &format!("/api/approve/{plan}"),
                json!({})
            )
            .await
            .0,
            200
        );
    }

    #[tokio::test]
    async fn hidden_commands_look_unknown() {
        let r = dev();
        let (a, _) = post(&r, Some("dev-sales"), "/api/invoice/list", json!({})).await;
        let (b, _) = post(&r, Some("dev-sales"), "/api/nothing/list", json!({})).await;
        assert_eq!((a, b), (404, 404));
    }

    #[test]
    fn mcp_lists_and_calls_tools() {
        let app = App::new();
        app.seed_demo();
        let p = app::dev_principal("dev-agent", &app).unwrap();
        let mut v = obop_mcp::Session::new();
        let list = obop_mcp::handle(
            &app.dispatcher,
            &p,
            &mut v,
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
        )
        .unwrap();
        let list: J = serde_json::from_str(&list).unwrap();
        let names: Vec<_> = list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert!(names.contains(&"party__get") && names.contains(&"invoice__post"));
        let call = obop_mcp::handle(&app.dispatcher, &p, &mut v, r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"party__list","arguments":{}}}"#).unwrap();
        let call: J = serde_json::from_str(&call).unwrap();
        let text = call["result"]["content"][0]["text"].as_str().unwrap();
        assert!(
            text.contains("NAME_")
                && !text.contains("Ada Example")
                && text.contains("party.tax_id")
        );
        assert!(
            obop_mcp::handle(
                &app.dispatcher,
                &p,
                &mut v,
                r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#
            )
            .is_none()
        );
    }

    #[tokio::test]
    async fn admin_installs_a_module_over_rest_and_it_appears_everywhere() {
        let (r, auth) = real();
        auth.create_user(
            "root",
            "an admin password!",
            &["platform.admin".to_string()],
        )
        .unwrap();
        let admin = login(&r, "root", "an admin password!").await;
        let sam = login(&r, "sam", "another long password").await;

        // A non-admin cannot even see the command.
        assert_eq!(
            post(&r, Some(&sam), "/api/marketplace_listing/list", json!({}))
                .await
                .0,
            404
        );
        let (s, b) = post(&r, Some(&admin), "/api/marketplace_listing/list", json!({})).await;
        assert_eq!(s, 200);
        assert!(
            b["value"]
                .as_array()
                .unwrap()
                .iter()
                .any(|l| l["id"] == "fleet")
        );

        assert_eq!(
            post(&r, Some(&admin), "/api/fleet_vehicle/list", json!({}))
                .await
                .0,
            404
        );
        assert_eq!(
            post(
                &r,
                Some(&admin),
                "/api/marketplace_listing/install",
                json!({"id": "fleet"})
            )
            .await
            .0,
            200
        );
        let (s, b) = post(
            &r,
            Some(&admin),
            "/api/fleet_vehicle/create",
            json!({"plate": "KLM-42", "driver": "Dana Example", "state": "available"}),
        )
        .await;
        assert_eq!(s, 200, "{b}");
        let id = b["value"]["id"].as_str().unwrap().to_string();
        assert_eq!(
            post(
                &r,
                Some(&admin),
                "/api/fleet_vehicle/dispatch",
                json!({"id": id})
            )
            .await
            .0,
            200
        );
        // sam holds no fleet group, so the new models are invisible to them.
        assert_eq!(
            post(&r, Some(&sam), "/api/fleet_vehicle/list", json!({}))
                .await
                .0,
            404
        );

        // An admin's agent token (scoped to platform.admin) can only propose an uninstall.
        let (_, b) = post(
            &r,
            Some(&admin),
            "/api/auth/agent-token",
            json!({"scopes": ["platform.admin"]}),
        )
        .await;
        let agent = b["token"].as_str().unwrap().to_string();
        assert_eq!(
            post(
                &r,
                Some(&agent),
                "/api/module/uninstall",
                json!({"id": "fleet"})
            )
            .await
            .0,
            202
        );
        assert_eq!(
            post(&r, Some(&admin), "/api/fleet_vehicle/list", json!({}))
                .await
                .0,
            200
        );
        assert_eq!(
            post(
                &r,
                Some(&admin),
                "/api/module/uninstall",
                json!({"id": "fleet"})
            )
            .await
            .0,
            200
        );
        assert_eq!(
            post(&r, Some(&admin), "/api/fleet_vehicle/list", json!({}))
                .await
                .0,
            404
        );
    }

    /// Regression: the PostgreSQL client panics when used on an async worker thread, which took
    /// every deployed instance down on its first login. Needs `OBOP_TEST_POSTGRES_URL`.
    #[tokio::test(flavor = "multi_thread")]
    async fn postgres_backed_instance_serves_requests_inside_the_runtime() {
        let Ok(url) = std::env::var("OBOP_TEST_POSTGRES_URL") else {
            eprintln!("skipped: set OBOP_TEST_POSTGRES_URL");
            return;
        };
        let user = format!("pg{}@example.test", std::process::id());
        let router = tokio::task::spawn_blocking({
            let user = user.clone();
            move || {
                let app = App::with_store(obop_commands::Store::open(&url).unwrap());
                app.seed_demo();
                let auth = Arc::new(Auth::with_test_params(app.store.backend()));
                auth.create_user(&user, "correct horse battery", &app.all_groups())
                    .unwrap();
                obop_http::router(
                    obop_http::HttpState::new(app.dispatcher.clone(), auth),
                    None,
                )
            }
        })
        .await
        .unwrap();
        let token = login(&router, &user, "correct horse battery").await;
        let (s, b) = post(&router, Some(&token), "/api/party/list", json!({})).await;
        assert_eq!(s, 200, "{b}");
        assert!(b["value"].as_array().is_some_and(|v| !v.is_empty()));
        // Dropping the PostgreSQL client also blocks, so drop it off the async threads too.
        tokio::task::spawn_blocking(move || drop(router))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn meta_endpoint_describes_what_the_caller_can_see() {
        let (r, auth) = real();
        auth.create_user(
            "root",
            "an admin password!",
            &["platform.admin".to_string()],
        )
        .unwrap();
        let get = |token: String| {
            let r = r.clone();
            async move {
                let resp = r
                    .oneshot(
                        Request::get("/api/meta")
                            .header("authorization", format!("Bearer {token}"))
                            .body(Body::empty())
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                let status = resp.status().as_u16();
                (
                    status,
                    serde_json::from_slice::<J>(
                        &resp.into_body().collect().await.unwrap().to_bytes(),
                    )
                    .unwrap_or(J::Null),
                )
            }
        };
        assert_eq!(get("obop_forged".into()).await.0, 401);
        let sam = login(&r, "sam", "another long password").await;
        let (s, b) = get(sam).await;
        assert_eq!(s, 200);
        let ids: Vec<_> = b["modules"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap())
            .collect();
        assert!(ids.contains(&"crm") && ids.contains(&"base"));
        assert!(!ids.contains(&"invoicing"), "sam holds no invoicing group");
        let party = b["modules"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|m| m["models"].as_array().unwrap())
            .find(|m| m["name"] == "party")
            .unwrap();
        assert!(
            party["fields"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f["name"] == "tax_id" && f["class"] == "financial")
        );
        let root = login(&r, "root", "an admin password!").await;
        let (_, b) = get(root).await;
        assert!(
            b["modules"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["id"] == "platform"),
            "admins also get the customize models"
        );
    }

    async fn get_meta(r: &axum::Router, token: &str) -> J {
        let resp = r
            .clone()
            .oneshot(
                Request::get("/api/meta")
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap()
    }

    /// The contract the UI builds on for D48 and D49: `can_delete`, the transition of each
    /// action, the shape of `search`, implicit transitions over REST, delete and its errors.
    #[tokio::test]
    async fn workflow_governance_delete_and_search_over_rest() {
        let r = dev();
        let meta = get_meta(&r, "dev-sales").await;
        let models: Vec<&J> = meta["modules"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|m| m["models"].as_array().unwrap())
            .collect();
        let lead = models.iter().find(|m| m["name"] == "lead").unwrap();
        assert_eq!(lead["can_delete"], true);
        let action = |id: &str| {
            lead["actions"]
                .as_array()
                .unwrap()
                .iter()
                .find(|a| a["id"] == id)
                .unwrap_or_else(|| panic!("no action {id}"))
                .clone()
        };
        let won = action("lead.mark_won");
        assert_eq!(
            (&won["field"], &won["from"], &won["to"]),
            (&json!("stage"), &J::Null, &json!("won"))
        );
        let q = action("lead.qualify");
        assert_eq!(
            (&q["field"], &q["from"], &q["to"], &q["needs_approval"]),
            (
                &json!("stage"),
                &json!("new"),
                &json!("qualified"),
                &json!(false)
            )
        );
        // The generated commands are not listed as actions.
        assert!(
            lead["actions"].as_array().unwrap().iter().all(|a| !a["id"]
                .as_str()
                .unwrap()
                .ends_with(".delete")
                && !a["id"].as_str().unwrap().ends_with(".search"))
        );
        // A principal that may not write cannot delete: the invoice is not even visible.
        assert!(models.iter().all(|m| m["name"] != "invoice"));

        // A kanban drag is `update` with the new stage; it follows the transitions.
        let (_, rows) = post(&r, Some("dev-sales"), "/api/lead/list", json!({})).await;
        let id = rows["value"][0]["id"].as_str().unwrap().to_string();
        let stage = rows["value"][0]["stage"].as_str().unwrap().to_string();
        assert_eq!(stage, "qualified");
        let (s, b) = post(
            &r,
            Some("dev-sales"),
            "/api/lead/update",
            json!({"id": id, "stage": "qualified", "title": "kept"}),
        )
        .await;
        assert_eq!(s, 200, "unchanged stage is not a transition: {b}");
        let (s, b) = post(
            &r,
            Some("dev-sales"),
            "/api/lead/update",
            json!({"id": id, "stage": "won"}),
        )
        .await;
        assert_eq!((s, &b["value"]["stage"]), (200, &json!("won")), "{b}");
        let (s, b) = post(
            &r,
            Some("dev-sales"),
            "/api/lead/create",
            json!({"title": "x", "stage": "won"}),
        )
        .await;
        assert_eq!(s, 400);
        assert!(
            b["error"].as_str().unwrap().contains("starts as \"new\""),
            "{b}"
        );
        let (s, b) = post(
            &r,
            Some("dev-sales"),
            "/api/lead/update",
            json!({"id": id, "stage": "zzz"}),
        )
        .await;
        assert_eq!(s, 400);
        assert!(
            b["error"]
                .as_str()
                .unwrap()
                .contains("one of: new, qualified, won, lost"),
            "{b}"
        );

        // An agent proposing an implicit post gets the usual 202 plan; an admin approves it.
        let (_, inv) = post(&r, Some("dev-admin"), "/api/invoice/list", json!({})).await;
        let inv_id = inv["value"][0]["id"].as_str().unwrap().to_string();
        let (s, b) = post(
            &r,
            Some("dev-agent"),
            "/api/invoice/update",
            json!({"id": inv_id, "state": "posted"}),
        )
        .await;
        assert_eq!(s, 202, "{b}");
        assert_eq!(b["approval_required"], true);
        let plan = b["plan_id"].as_str().unwrap().to_string();
        let (_, now) = post(
            &r,
            Some("dev-admin"),
            "/api/invoice/get",
            json!({"id": inv_id}),
        )
        .await;
        assert_eq!(now["value"]["state"], "draft");
        let (s, b) = post(
            &r,
            Some("dev-admin"),
            &format!("/api/approve/{plan}"),
            json!({}),
        )
        .await;
        assert_eq!(s, 200, "{b}");
        assert_eq!(b["value"]["state"], "posted");
        let number = b["value"]["number"].as_str().unwrap_or_default();
        assert!(
            number.starts_with("INV-") && number.ends_with("-00001"),
            "the post action ran: {b}"
        );

        // search: {rows, total}; list keeps returning a bare array.
        let (s, b) = post(
            &r,
            Some("dev-sales"),
            "/api/lead/search",
            json!({"filter": [{"field": "title", "op": "contains", "value": "KEP"}], "limit": 1, "order": [{"field": "title", "dir": "desc"}]}),
        )
        .await;
        assert_eq!(s, 200, "{b}");
        assert_eq!(b["value"]["total"], 1);
        assert_eq!(b["value"]["rows"].as_array().unwrap().len(), 1);
        let (_, l) = post(&r, Some("dev-sales"), "/api/lead/list", json!({"limit": 1})).await;
        assert!(l["value"].is_array());
        // The agent cannot filter on a masked field; the error is the unknown-field one.
        let (s, b) = post(
            &r,
            Some("dev-agent"),
            "/api/party/search",
            json!({"filter": [{"field": "email", "op": "eq", "value": "ada@example.test"}]}),
        )
        .await;
        assert_eq!(s, 400);
        assert_eq!(b["error"], "unknown field party.email");
        let (_, b2) = post(
            &r,
            Some("dev-agent"),
            "/api/party/search",
            json!({"filter": [{"field": "nonexistent", "op": "eq", "value": "x"}]}),
        )
        .await;
        assert_eq!(b2["error"], "unknown field party.nonexistent");

        // delete: referenced records are refused with the referrers named; an agent proposes.
        let (_, ps) = post(&r, Some("dev-admin"), "/api/party/list", json!({})).await;
        let pid = ps["value"][0]["id"].as_str().unwrap().to_string();
        let (s, b) = post(
            &r,
            Some("dev-admin"),
            "/api/party/delete",
            json!({"id": pid}),
        )
        .await;
        assert_eq!(s, 400);
        assert!(
            b["error"]
                .as_str()
                .unwrap()
                .contains("still referenced by sale_order (1)"),
            "{b}"
        );
        let (_, leads) = post(&r, Some("dev-admin"), "/api/lead/list", json!({})).await;
        let lead_id = leads["value"][0]["id"].as_str().unwrap().to_string();
        let (s, b) = post(
            &r,
            Some("dev-agent"),
            "/api/lead/delete",
            json!({"id": lead_id}),
        )
        .await;
        assert_eq!((s, &b["approval_required"]), (202, &json!(true)));
        let plan = b["plan_id"].as_str().unwrap().to_string();
        let (s, _) = post(
            &r,
            Some("dev-admin"),
            &format!("/api/approve/{plan}"),
            json!({}),
        )
        .await;
        assert_eq!(s, 200);
        let (s, _) = post(
            &r,
            Some("dev-admin"),
            "/api/lead/get",
            json!({"id": lead_id}),
        )
        .await;
        assert_eq!(s, 400, "the lead is gone");
        // sam-like users who cannot write cannot delete: dev-sales has no invoicing groups.
        let (s, _) = post(
            &r,
            Some("dev-sales"),
            "/api/invoice/delete",
            json!({"id": inv_id}),
        )
        .await;
        assert_eq!(s, 404);
    }

    #[tokio::test]
    async fn meta_exposes_field_kinds_and_bad_types_are_http_400() {
        let (r, _) = real();
        let ada = login(&r, "ada", "correct horse battery").await;
        let resp = r
            .clone()
            .oneshot(
                Request::get("/api/meta")
                    .header("authorization", format!("Bearer {ada}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 200);
        let b: J =
            serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
        let field = |model: &str, name: &str| -> J {
            b["modules"]
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|m| m["models"].as_array().unwrap())
                .find(|m| m["name"] == model)
                .unwrap()["fields"]
                .as_array()
                .unwrap()
                .iter()
                .find(|f| f["name"] == name)
                .unwrap_or_else(|| panic!("{model}.{name}"))
                .clone()
        };
        let stage = field("lead", "stage");
        assert_eq!(stage["kind"], "select");
        assert_eq!(stage["options"], json!(["new", "qualified", "won", "lost"]));
        assert_eq!(stage["required"], false);
        assert!(stage["class"].is_string() && stage["personal_data"].is_boolean());
        let party = field("sale_order", "party_id");
        assert_eq!(
            (party["kind"].as_str(), party["to"].as_str()),
            (Some("ref"), Some("party"))
        );
        assert!(party.get("options").is_none());
        let total = field("sale_order", "total_minor");
        assert_eq!(total["kind"], "money");
        assert!(total.get("to").is_none() && total.get("options").is_none());
        assert_eq!(field("party", "name")["required"], true);
        assert_eq!(field("party", "notes")["kind"], "longtext");
        assert_eq!(field("party", "email")["kind"], "text");

        let (s, e) = post(
            &r,
            Some(&ada),
            "/api/lead/create",
            json!({"title": "x", "expected_revenue_minor": 12.5}),
        )
        .await;
        assert_eq!(s, 400, "{e}");
        assert!(
            e.to_string()
                .contains("lead.expected_revenue_minor must be an integer in minor currency units"),
            "{e}"
        );
        // D56/D57/D58 flags: the total of an order is computed, an invoice number is a sequence,
        // the stage of a lead is governed, and every field says so.
        assert_eq!(total["computed"], true);
        assert_eq!(field("sale_order", "number")["sequence"], true);
        assert_eq!(field("sale_order", "number")["unique"], true);
        assert_eq!(field("invoice", "number")["sequence"], true);
        assert_eq!(stage["governed"], true);
        assert_eq!(field("sale_order", "currency")["computed"], false);
        assert_eq!(field("product", "sku")["unique"], true);
        let (s, e) = post(
            &r,
            Some(&ada),
            "/api/sale_order/create",
            json!({"total_minor": 12}),
        )
        .await;
        assert_eq!(s, 400, "{e}");
        assert!(
            e.to_string()
                .contains("total_minor is computed and read-only"),
            "{e}"
        );
        let (s, e) = post(
            &r,
            Some(&ada),
            "/api/lead/create",
            json!({"title": "x", "stage": "maybe"}),
        )
        .await;
        assert_eq!(s, 400);
        assert!(
            e.to_string()
                .contains("lead.stage must be one of: new, qualified, won, lost"),
            "{e}"
        );
        let (s, _) = post(
            &r,
            Some(&ada),
            "/api/sale_order/create",
            json!({"party_id": "ghost"}),
        )
        .await;
        assert_eq!(s, 400);
        let (s, b) = post(
            &r,
            Some(&ada),
            "/api/lead/create",
            json!({"title": "ok", "stage": "new", "expected_revenue_minor": 1000}),
        )
        .await;
        assert_eq!(s, 200, "{b}");
    }

    #[tokio::test]
    async fn openapi_documents_are_served_and_unknown_api_paths_answer_json() {
        let (r, _) = real();
        let get = |r: axum::Router, path: &'static str, token: Option<String>| async move {
            let mut b = Request::get(path).header("host", "inst.test");
            if let Some(t) = token {
                b = b.header("authorization", format!("Bearer {t}"));
            }
            let resp = r.oneshot(b.body(Body::empty()).unwrap()).await.unwrap();
            let status = resp.status().as_u16();
            let ct = resp
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_string();
            let body: J =
                serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes())
                    .unwrap_or(J::Null);
            (status, ct, body)
        };
        // Anonymous: only sign-in and discovery; signed in: the commands this token may use.
        let (s, _, anon) = get(r.clone(), "/api/openapi.json", None).await;
        assert_eq!(s, 200);
        assert_eq!(anon["openapi"], "3.1.0");
        assert!(
            anon["paths"]["/api/auth/login"].is_object()
                && anon["paths"]["/api/party/list"].is_null()
        );
        let sam = login(&r, "sam", "another long password").await;
        let (_, _, doc) = get(r.clone(), "/api/openapi.json", Some(sam)).await;
        assert!(doc["paths"]["/api/party/list"]["post"]["operationId"].is_string());
        assert!(
            doc["paths"]["/api/invoice/list"].is_null(),
            "sam holds no invoicing group"
        );
        assert_eq!(
            doc["components"]["schemas"]["party"]["properties"]["name"]["type"],
            "string"
        );
        // Unknown API paths are JSON with a code and a hint, never the HTML shell.
        let (s, ct, body) = get(r.clone(), "/api/definitely/not/there", None).await;
        assert_eq!((s, ct.as_str()), (404, "application/json"));
        assert_eq!(body["code"], "not_found");
        assert!(body["hint"].is_string());
    }

    #[tokio::test]
    async fn the_control_plane_publishes_openapi_and_structured_errors() {
        let backend = obop_storage::open("memory:").unwrap();
        let platform = obop_platform::Platform::new(
            Arc::new(Auth::with_test_params(backend.clone())),
            backend,
            Arc::new(obop_platform::provision::Fake::default()),
        );
        let r = obop_http::platform_router(Arc::new(obop_platform::Api(platform)), None);
        let resp = r
            .clone()
            .oneshot(
                Request::get("/openapi.json")
                    .header("host", "x.test")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
        let doc: J =
            serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(
            doc["paths"]["/api/platform/instances"]["post"]["operationId"],
            "createInstance"
        );
        let (s, b) = post(&r, None, "/api/platform/instances", json!({"name": "acme"})).await;
        assert_eq!((s, b["code"].as_str()), (401, Some("unauthorized")));
        assert!(b["hint"].is_string());
    }

    #[tokio::test]
    async fn the_control_plane_answers_503_when_the_store_is_busy_not_401_or_404() {
        use obop_storage::testing::Flaky;
        // D74: the control plane's database is pooled too. A sign-in that meets a full pool is not
        // "invalid username or password", and a release feed that cannot be read is not "none".
        let (flaky, backend) = Flaky::memory();
        let platform = obop_platform::Platform::new(
            Arc::new(Auth::with_test_params(backend.clone())),
            backend,
            Arc::new(obop_platform::provision::Fake::default()),
        );
        let r = obop_http::platform_router(Arc::new(obop_platform::Api(platform)), None);
        let (s, b) = post(
            &r,
            None,
            "/api/platform/signup",
            json!({"email": "ada@example.test", "password": "correct horse battery"}),
        )
        .await;
        assert_eq!(s, 200, "{b}");
        let login = json!({"email": "ada@example.test", "password": "correct horse battery"});
        let (s, _) = post(&r, None, "/api/platform/login", login.clone()).await;
        assert_eq!(s, 200, "healthy: signed in");
        flaky.refuse_next(1);
        let resp = r
            .clone()
            .oneshot(
                Request::post("/api/platform/login")
                    .header("content-type", "application/json")
                    .body(Body::from(login.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), 503, "not 401 invalid username or password");
        assert_eq!(resp.headers()["retry-after"], "1");
        let body: J =
            serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(body["code"], "storage_busy");
    }

    #[tokio::test]
    async fn platform_signup_to_instance_over_http() {
        let backend = obop_storage::open("memory:").unwrap();
        let platform = obop_platform::Platform::new(
            Arc::new(Auth::with_test_params(backend.clone())),
            backend,
            Arc::new(obop_platform::provision::Fake::default()),
        );
        let r = obop_http::platform_router(Arc::new(obop_platform::Api(platform)), None);
        let (s, b) = post(
            &r,
            None,
            "/api/platform/signup",
            json!({"email": "ada@example.test", "password": "correct horse battery"}),
        )
        .await;
        assert_eq!(s, 200, "{b}");
        let tok = b["token"].as_str().unwrap().to_string();
        assert_eq!(
            post(&r, None, "/api/platform/instances", json!({"name": "acme"}))
                .await
                .0,
            401
        );
        let (s, b) = post(
            &r,
            Some(&tok),
            "/api/platform/instances",
            json!({"name": "Acme Trading"}),
        )
        .await;
        assert_eq!((s, b["slug"].as_str()), (202, Some("acme-trading")));
        let id = b["id"].as_str().unwrap().to_string();
        let mut status = String::new();
        for _ in 0..100 {
            let resp = r
                .clone()
                .oneshot(
                    Request::get("/api/platform/instances")
                        .header("authorization", format!("Bearer {tok}"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let v: J =
                serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes())
                    .unwrap();
            status = v["instances"][0]["status"].as_str().unwrap().to_string();
            if status == "running" {
                assert_eq!(v["instances"][0]["url"], "https://acme-trading.fake.test");
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert_eq!(status, "running");
        let path = format!("/api/platform/instances/{id}/delete");
        let (s, b) = post(&r, Some(&tok), &path, json!({})).await;
        assert_eq!((s, b["status"].as_str()), (202, Some("deleting")));
        assert!(
            b.get("phase").is_some(),
            "the live phase is part of the record"
        );
        // Once the background teardown finishes the instance is gone.
        let mut last = 0;
        for _ in 0..100 {
            last = post(&r, Some(&tok), &path, json!({})).await.0;
            if last == 404 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert_eq!(last, 404);
    }

    /// The control-plane router with the forum and status page merged in, as `platform serve`
    /// builds it: the new routes work and the platform API and static fallback are untouched.
    #[tokio::test]
    async fn community_and_status_do_not_shadow_the_platform_routes() {
        // A directory of this run's own, removed when the test ends (after the stores are closed).
        let _guard = obop_storage::testing::TempPath::dir("obop-site");
        let dir = _guard.path().to_path_buf();
        std::fs::write(dir.join("index.html"), "<h1>static home</h1>").unwrap();
        let backend = obop_storage::open("memory:").unwrap();
        let auth = Arc::new(Auth::with_test_params(backend.clone()));
        let platform = obop_platform::Platform::new(
            auth.clone(),
            backend.clone(),
            Arc::new(obop_platform::provision::Fake::default()),
        );
        let community =
            obop_community::Community::open(obop_community::Config::default(), auth, backend)
                .unwrap();
        let r = obop_http::platform_router(Arc::new(obop_platform::Api(platform)), dir.to_str())
            .merge(obop_http::community::router(community));
        let text = |resp: axum::response::Response| async move {
            let s = resp.status().as_u16();
            let b = resp.into_body().collect().await.unwrap().to_bytes();
            (s, String::from_utf8_lossy(&b).into_owned())
        };
        let (s, b) = text(
            r.clone()
                .oneshot(Request::get("/").body(Body::empty()).unwrap())
                .await
                .unwrap(),
        )
        .await;
        assert_eq!((s, b.as_str()), (200, "<h1>static home</h1>"));
        let (s, b) = text(
            r.clone()
                .oneshot(Request::get("/community").body(Body::empty()).unwrap())
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(s, 200);
        assert!(b.contains("obop community") && b.contains("Announcements"));
        let (s, b) = text(
            r.clone()
                .oneshot(
                    Request::get("/community/t/1")
                        .header("accept", "text/markdown")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(s, 404, "{b}");
        let (s, b) = text(
            r.clone()
                .oneshot(
                    Request::get("/status/api/v2/status.json")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(s, 200);
        assert!(b.contains("\"indicator\":\"none\""), "{b}");
        // A POST body larger than the limit is refused before it reaches the application.
        let big = "x=".to_string() + &"a".repeat(70_000);
        let resp = r
            .clone()
            .oneshot(
                Request::post("/community/login")
                    .header("content-type", "application/x-www-form-urlencoded")
                    .body(Body::from(big))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 413);
        // The JSON platform API still works next to it.
        let (s, b) = post(
            &r,
            None,
            "/api/platform/signup",
            json!({"email": "ada@example.test", "password": "correct horse battery"}),
        )
        .await;
        assert_eq!(s, 200, "{b}");
        assert!(b["token"].as_str().is_some());
        let (s, _) = post(
            &r,
            None,
            "/api/platform/login",
            json!({"email": "ada@example.test", "password": "wrong wrong wrong"}),
        )
        .await;
        assert_eq!(s, 401);
        // The same account signs in to the forum.
        let resp = r
            .clone()
            .oneshot(
                Request::get("/community/login")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let csrf = resp
            .headers()
            .get_all("set-cookie")
            .iter()
            .find_map(|c| {
                c.to_str()
                    .ok()?
                    .strip_prefix("obop_csrf=")
                    .map(|v| v.split(';').next().unwrap_or("").to_string())
            })
            .expect("csrf cookie");
        let resp = r
            .clone()
            .oneshot(
                Request::post("/community/login")
                    .header("cookie", format!("obop_csrf={csrf}"))
                    .header("content-type", "application/x-www-form-urlencoded")
                    .body(Body::from(format!(
                        "csrf={csrf}&email=ada%40example.test&password=correct+horse+battery"
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 303);
        assert!(
            resp.headers()
                .get_all("set-cookie")
                .iter()
                .any(|c| c.to_str().unwrap().starts_with("obop_session="))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn modules_check_accepts_every_shipped_package_and_fails_on_a_bad_one() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut files = Vec::new();
        for dir in ["packages", "docs/modules"] {
            for e in std::fs::read_dir(root.join(dir)).unwrap() {
                let p = e.unwrap().path();
                if p.extension().is_some_and(|x| x == "toml") {
                    files.push(p.to_string_lossy().to_string());
                }
            }
        }
        assert!(files.len() >= 23, "{files:?}");
        let refs: Vec<&str> = files.iter().map(String::as_str).collect();
        assert!(modules_check_files(&refs, false).is_ok());

        let builtin = App::new().modules;
        let fleet = std::fs::read_to_string(root.join("packages/fleet.toml")).unwrap();
        for (broken, want) in [
            (
                fleet.replace("class = \"none\"", "class = \"bogus\""),
                "unknown data class",
            ),
            (
                std::fs::read_to_string(root.join("packages/accounting.toml"))
                    .unwrap()
                    .replace("base = \"^0.2\"", "ghost = \"^0.2\""),
                "needs module ghost",
            ),
            (format!("{fleet}\nbogus = 1"), "invalid obop.toml"),
        ] {
            let errors = obop_pkg::check_manifest(&broken, &builtin);
            assert!(
                errors.iter().any(|e| e.contains(want)),
                "{want}: {errors:?}"
            );
        }
        // A directory of this run's own, removed when the test ends (after the stores are closed).
        let _guard = obop_storage::testing::TempPath::dir("obop-check");
        let dir = _guard.path().to_path_buf();
        let bad = dir.join("bad.toml");
        std::fs::write(&bad, fleet.replace("0.3.5", "2")).unwrap();
        let good = root.join("packages/fleet.toml");
        let (bad_s, good_s) = (
            bad.to_string_lossy().to_string(),
            good.to_string_lossy().to_string(),
        );
        assert!(
            modules_check_files(&[&bad_s], false).is_err(),
            "non-zero exit"
        );
        assert!(
            modules_check_files(&[&good_s, &bad_s], false).is_err(),
            "one bad file fails the run"
        );
        assert!(modules_check_files(&["/no/such/file.toml"], false).is_err());
    }

    #[test]
    fn dev_auth_binds_only_loopback() {
        assert!(
            is_loopback("127.0.0.1:8080") && is_loopback("localhost:1") && is_loopback("[::1]:9")
        );
        assert!(!is_loopback("0.0.0.0:8080") && !is_loopback("10.0.0.5:80"));
    }

    #[test]
    fn all_groups_cover_every_module() {
        let g = App::new().all_groups();
        for want in [
            "base.user",
            "privacy.officer",
            "product.cost_viewer",
            "invoicing.manager",
        ] {
            assert!(g.iter().any(|x| x == want), "{want}");
        }
    }

    #[test]
    fn every_linked_module_passes_the_gate() {
        let app = App::new();
        for m in &app.modules {
            let found = obop_registry::check_module(m);
            assert!(found.is_empty(), "{}: {found:?}", m.id);
        }
        // Effects reach across modules (a confirmed order creates an invoice): checked against
        // all the linked modules together, where an unknown model is an error.
        let all: Vec<std::sync::Arc<obop_registry::ModelDef>> = app
            .modules
            .iter()
            .flat_map(|m| m.models.iter().cloned().map(std::sync::Arc::new))
            .collect();
        let look = |n: &str| all.iter().find(|m| m.name == n).cloned();
        for m in &app.modules {
            let v = obop_registry::check_module_in(m, &look);
            assert!(v.is_empty(), "{}: {v:?}", m.id);
        }
    }
    /// D52 over HTTP: `/api/meta` carries `labels`, `descriptions` and `option_labels` exactly
    /// where a translation exists, for built-in modules and for installed packages, and nothing
    /// (not even an empty map) where there is none.
    #[tokio::test]
    async fn meta_endpoint_carries_server_labels_only_where_translated() {
        let (r, auth) = real();
        auth.create_user(
            "root",
            "an admin password!",
            &["platform.admin".to_string()],
        )
        .unwrap();
        let admin = &login(&r, "root", "an admin password!").await;
        let partial = format!(
            "{}\n\n{}",
            include_str!("../../../packages/fleet.toml").replace("0.2.0", "0.3.0"),
            r#"
[labels.de.module]
name = "Fuhrpark"
description = "Fahrzeuge und Fahrer"

[labels.de.model.fleet_vehicle]
name = "Fahrzeug"

[labels.de.model.fleet_vehicle.field.plate]
label = "Kennzeichen"
description = "Amtliches Kennzeichen"

[labels.de.model.fleet_vehicle.field.fuel.options]
diesel = "Diesel"
electric = "Elektro"

[labels.de.model.fleet_vehicle.action.dispatch]
label = "In Betrieb nehmen"
"#
        );
        let (s, b) = post(
            &r,
            Some(admin.as_str()),
            "/api/module/install",
            json!({"manifest": partial}),
        )
        .await;
        assert_eq!(s, 200, "{b}");

        let meta = get_meta(&r, admin.as_str()).await;
        let modules = meta["modules"].as_array().unwrap();
        let fleet = modules.iter().find(|m| m["id"] == "fleet").unwrap();
        assert_eq!(fleet["name"], "Fleet");
        assert_eq!(fleet["labels"], json!({"de": "Fuhrpark"}));
        assert_eq!(fleet["descriptions"], json!({"de": "Fahrzeuge und Fahrer"}));
        assert!(
            fleet["description"]
                .as_str()
                .unwrap()
                .starts_with("Vehicles")
        );
        let vehicle = fleet["models"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["name"] == "fleet_vehicle")
            .unwrap();
        assert_eq!(vehicle["labels"], json!({"de": "Fahrzeug"}));
        assert!(
            vehicle.get("descriptions").is_none(),
            "no description translated, so no key"
        );
        let field = |n: &str| {
            vehicle["fields"]
                .as_array()
                .unwrap()
                .iter()
                .find(|f| f["name"] == n)
                .unwrap()
                .clone()
        };
        let plate = field("plate");
        assert_eq!(plate["labels"], json!({"de": "Kennzeichen"}));
        assert_eq!(
            plate["descriptions"],
            json!({"de": "Amtliches Kennzeichen"})
        );
        assert!(plate.get("option_labels").is_none());
        let fuel = field("fuel");
        assert!(fuel.get("labels").is_none() && fuel.get("descriptions").is_none());
        assert_eq!(
            fuel["option_labels"],
            json!({"diesel": {"de": "Diesel"}, "electric": {"de": "Elektro"}})
        );
        assert_eq!(
            fuel["options"][0], "petrol",
            "the options themselves stay English"
        );
        let vin = field("vin");
        assert!(vin.get("labels").is_none() && vin.get("option_labels").is_none());
        let action = |id: &str| {
            vehicle["actions"]
                .as_array()
                .unwrap()
                .iter()
                .find(|a| a["id"] == id)
                .unwrap()
                .clone()
        };
        assert_eq!(
            action("fleet_vehicle.dispatch")["labels"],
            json!({"de": "In Betrieb nehmen"})
        );
        assert!(
            action("fleet_vehicle.return_to_pool")
                .get("labels")
                .is_none()
        );

        // Built-in modules ship all six languages, declared in their registry metadata.
        let crm = modules.iter().find(|m| m["id"] == "crm").unwrap();
        for lang in ["de", "fr", "pl", "fi", "sv", "es"] {
            assert!(crm["labels"][lang].is_string(), "crm module {lang}");
            let lead = &crm["models"][0];
            assert!(lead["labels"][lang].is_string(), "lead {lang}");
            let stage = lead["fields"]
                .as_array()
                .unwrap()
                .iter()
                .find(|f| f["name"] == "stage")
                .unwrap();
            assert!(stage["labels"][lang].is_string(), "stage {lang}");
            for o in ["new", "qualified", "won", "lost"] {
                assert!(stage["option_labels"][o][lang].is_string(), "{o} {lang}");
            }
            let qualify = lead["actions"]
                .as_array()
                .unwrap()
                .iter()
                .find(|a| a["id"] == "lead.qualify")
                .unwrap();
            assert!(qualify["labels"][lang].is_string(), "qualify {lang}");
        }
        let stage = crm["models"][0]["fields"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["name"] == "stage")
            .unwrap();
        assert_ne!(
            stage["option_labels"]["won"]["de"], "Won",
            "translated, not copied"
        );

        // The admin app itself is translated too.
        let platform = modules.iter().find(|m| m["id"] == "platform").unwrap();
        assert!(platform["labels"]["fi"].is_string());

        // Uninstalling removes the labels with the module.
        let (s, _) = post(
            &r,
            Some(admin.as_str()),
            "/api/module/uninstall",
            json!({"id": "fleet"}),
        )
        .await;
        assert_eq!(s, 200);
        let meta = get_meta(&r, admin.as_str()).await;
        assert!(
            meta["modules"]
                .as_array()
                .unwrap()
                .iter()
                .all(|m| m["id"] != "fleet")
        );
    }

    /// D52 amendment: a text field that shows the label of an option is described in `/api/meta`
    /// for the back office and nowhere else. What the API stores, returns, filters and sorts by is
    /// the text itself, and a field without the attribute has no such keys.
    #[tokio::test]
    async fn a_text_field_that_shows_an_option_changes_only_the_metadata() {
        let (r, auth) = real();
        auth.create_user(
            "root",
            "an admin password!",
            &["platform.admin".to_string()],
        )
        .unwrap();
        let admin = &login(&r, "root", "an admin password!").await;
        let log = r#"
[module]
id = "fleetlog"
version = "0.1.0"
name = "Fleet log"
description = "What happened to a vehicle"
requires_core = "^0.2"

[module.dependencies]
fleet = ">=0.3, <1"

[[model]]
name = "fleetlog_entry"
description = "A log entry"
read_group = "fleetlog.user"
write_group = "fleetlog.manager"

  [[model.field]]
  name = "kind"
  description = "fuel or note"
  class = "none"

  [[model.field]]
  name = "text"
  description = "The fuel as a key, or a free note"
  class = "none"
  kind = "longtext"
  shows_option_of = "fleet_vehicle.fuel"
  when = 'kind == "fuel"'
"#;
        let fleet = format!(
            "{}\n\n{}",
            include_str!("../../../packages/fleet.toml"),
            "[labels.sv.model.fleet_vehicle.field.fuel.options]\nelectric = \"El\"\n"
        );
        for manifest in [fleet.as_str(), log] {
            let (s, b) = post(
                &r,
                Some(admin.as_str()),
                "/api/module/install",
                json!({"manifest": manifest}),
            )
            .await;
            assert_eq!(s, 200, "{b}");
        }

        let meta = get_meta(&r, admin.as_str()).await;
        let fields = |module: &str| -> Vec<J> {
            meta["modules"]
                .as_array()
                .unwrap()
                .iter()
                .find(|m| m["id"] == module)
                .unwrap()["models"][0]["fields"]
                .as_array()
                .unwrap()
                .clone()
        };
        let field = |module: &str, name: &str| -> J {
            fields(module)
                .into_iter()
                .find(|f| f["name"] == name)
                .unwrap()
        };
        let text = field("fleetlog", "text");
        assert_eq!(text["shows_option_of"], "fleet_vehicle.fuel");
        assert_eq!(text["shows_option_when"], "kind == \"fuel\"");
        assert_eq!(text["kind"], "longtext", "it is still a text field");
        assert!(text.get("option_labels").is_none() && text.get("options").is_none());
        let kind = field("fleetlog", "kind");
        assert!(kind.get("shows_option_of").is_none() && kind.get("shows_option_when").is_none());
        assert!(
            meta["modules"]
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|m| m["models"].as_array().unwrap())
                .flat_map(|m| m["fields"].as_array().unwrap())
                .filter(|f| f.get("shows_option_of").is_some())
                .count()
                == 1,
            "no other field has it"
        );
        // The labels come from the select it names, by its own translations.
        let fuel = field("fleet", "fuel");
        assert_eq!(fuel["option_labels"]["electric"]["sv"], "El");

        // The API keeps the text: the key is stored, returned, filtered by and sorted by as it is.
        for (kind, text) in [
            ("fuel", "electric"),
            ("note", "electric"),
            ("note", "diesel?"),
        ] {
            let (s, b) = post(
                &r,
                Some(admin.as_str()),
                "/api/fleetlog_entry/create",
                json!({"kind": kind, "text": text}),
            )
            .await;
            assert_eq!(s, 200, "{b}");
            assert_eq!(b["value"]["text"], text);
        }
        let (s, b) = post(
            &r,
            Some(admin.as_str()),
            "/api/fleetlog_entry/search?lang=sv",
            json!({"filter": [{"field": "text", "op": "eq", "value": "electric"}], "order": [{"field": "kind", "dir": "asc"}]}),
        )
        .await;
        assert_eq!(s, 200, "{b}");
        assert_eq!(b["value"]["total"], 2);
        let rows = b["value"]["rows"].as_array().unwrap();
        assert!(rows.iter().all(|x| x["text"] == "electric"), "{rows:?}");
        let (_, b) = post(
            &r,
            Some(admin.as_str()),
            "/api/fleetlog_entry/search",
            json!({"filter": [{"field": "text", "op": "eq", "value": "El"}]}),
        )
        .await;
        assert_eq!(b["value"]["total"], 0, "the label is not a value");
        let (_, b) = post(
            &r,
            Some(admin.as_str()),
            "/api/fleetlog_entry/search",
            json!({"order": [{"field": "text", "dir": "asc"}, {"field": "kind", "dir": "asc"}]}),
        )
        .await;
        let order: Vec<&str> = b["value"]["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x["text"].as_str().unwrap())
            .collect();
        assert_eq!(order, ["diesel?", "electric", "electric"]);
    }
}

/// Every bundled package, installed through the real installer and exercised through the one
/// dispatcher: sample records for every model, every declared action, the metadata gates, and
/// admin uninstall and reinstall.
#[cfg(test)]
mod bundled_packages {
    use super::*;
    use obop_commands::{ADMIN_GROUP, CallError, FieldInfo, ModelInfo};
    use obop_pkg::{Bundled, Manifest, Marketplace};
    use std::collections::{BTreeMap, BTreeSet, HashMap};

    /// Where the greedy walk over each model's actions (first action leading to a state not
    /// seen yet) must end, starting from the first option of `state`.
    const FINAL_STATE: &[(&str, &str)] = &[
        ("accounting_bank_statement_line", "reconciled"),
        ("accounting_fiscal_year", "closed"),
        ("accounting_move", "reversed"),
        ("accounting_se_vat_box", "verified"),
        ("accounting_se_vat_code", "verified"),
        ("accounting_se_vat_report", "filed"),
        ("accounting_period", "closed"),
        ("ecommerce_order", "refunded"),
        ("ecommerce_payment", "failed"),
        ("events_event", "done"),
        ("events_attendee", "checked_in"),
        ("email_marketing_campaign", "sent"),
        ("field_service_job", "done"),
        ("knowledge_article", "archived"),
        ("planning_shift", "confirmed"),
        ("pos_order", "refunded"),
        ("pos_session", "closed"),
        ("sign_request", "signed"),
        ("website_blog_post", "archived"),
        ("website_form_submission", "handled"),
        ("website_page", "archived"),
        ("appointments_appointment", "done"),
        ("documents_document", "archived"),
        ("expenses_expense", "paid"),
        ("fleet_vehicle", "in_service"),
        ("fleet_vehicle_driver", "suspended"),
        ("fleet_vehicle_service", "done"),
        ("helpdesk_ticket", "closed"),
        ("hr_employee", "offboarded"),
        ("hr_leave_request", "approved"),
        ("inventory_move", "done"),
        ("manufacturing_order", "done"),
        ("projects_milestone", "reached"),
        ("projects_project", "done"),
        ("projects_task", "done"),
        ("purchase_order", "received"),
        ("subscriptions_subscription", "cancelled"),
        ("timesheets_entry", "approved"),
        ("venue_bookings_booking", "played"),
    ];

    fn call(
        app: &App,
        p: &Principal,
        id: &str,
        input: Value,
    ) -> Result<obop_commands::Response, CallError> {
        app.dispatcher
            .call(Surface::Rest, p, &mut Vault::new(), id, &input)
    }

    fn by_id(id: &str) -> Value {
        Value::map([("id", Value::text(id))])
    }

    fn id_of(r: &obop_commands::Response) -> String {
        match &r.value {
            Value::Map(m) => match &m["id"] {
                Value::Text(t) => t.clone(),
                other => panic!("id is not text: {other:?}"),
            },
            other => panic!("no record in {other:?}"),
        }
    }

    fn all_manifests() -> Vec<Manifest> {
        Bundled
            .list()
            .unwrap()
            .iter()
            .map(|l| Manifest::parse(&Bundled.fetch(&l.id).unwrap()).unwrap())
            .collect()
    }

    /// Dependency order computed from `depends`; built-in module ids count as installed.
    fn install_order(app: &App, mut left: Vec<Manifest>) -> Vec<Manifest> {
        let mut have: BTreeSet<String> = app.modules.iter().map(|m| m.id.clone()).collect();
        let mut out = Vec::new();
        while !left.is_empty() {
            let at = left
                .iter()
                .position(|m| m.dependency_ids().iter().all(|d| have.contains(d)))
                .expect("a dependency cycle or a dependency that no package provides");
            let m = left.remove(at);
            have.insert(m.module.id.clone());
            out.push(m);
        }
        out
    }

    fn models_of(app: &App, p: &Principal) -> HashMap<String, ModelInfo> {
        app.dispatcher
            .meta(Surface::Rest, p)
            .into_iter()
            .flat_map(|m| m.models)
            .map(|m| (m.name.clone(), m))
            .collect()
    }

    /// The select field the actions of `model` move: the `field` of its first action, `state`
    /// for a model without actions. Most packages call it `state`; `accounting_se` also has
    /// `review`.
    fn state_field(model: &str) -> String {
        static FIELDS: std::sync::OnceLock<HashMap<String, String>> = std::sync::OnceLock::new();
        FIELDS
            .get_or_init(|| {
                all_manifests()
                    .iter()
                    .flat_map(|m| m.model.iter())
                    .filter_map(|x| Some((x.name.clone(), x.action.first()?.field.clone())))
                    .collect()
            })
            .get(model)
            .cloned()
            .unwrap_or_else(|| "state".to_string())
    }

    static UNIQUE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1);

    /// Builds sample records from field metadata, creating referenced records first.
    struct Maker<'a> {
        app: &'a App,
        meta: HashMap<String, ModelInfo>,
        pkg_models: BTreeSet<String>,
        pkg_user: Principal,
        admin: Principal,
        made: HashMap<String, String>,
    }

    impl Maker<'_> {
        fn input(&mut self, model: &str, state: Option<&str>, open: &mut Vec<String>) -> Value {
            let fields: Vec<FieldInfo> = self.meta[model].fields.clone();
            let mut m = BTreeMap::new();
            let mut number_seq: i64 = 0;
            let mut datetime_seq: i64 = 0;
            for f in fields {
                // Computed values, numbers and read-only fields (D95) are the system's to give.
                if f.computed || f.sequence || f.hints.as_ref().is_some_and(|h| h.readonly) {
                    continue;
                }
                let v = match f.kind {
                    // A unique field gets a value no earlier record has.
                    "text" if f.unique => {
                        let n = UNIQUE.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        let s = format!("sample-{n}");
                        match f.max_length {
                            // A field with a short `max_length` (D90) gets the tail of the number.
                            Some(max) if (max as usize) < s.chars().count() => {
                                let d = n.to_string();
                                let skip = d.chars().count().saturating_sub(max as usize);
                                Value::Text(d.chars().skip(skip).collect())
                            }
                            _ => Value::Text(s),
                        }
                    }
                    // A field with a format (K45): a currency field holds a currency code and an
                    // IBAN field an IBAN.
                    "text" if f.pattern == Some("currency_code") => Value::text("EUR"),
                    "text" if f.pattern == Some("vat_id") => Value::text("SE559412783801"),
                    "text" if f.pattern == Some("iban") || f.name.ends_with("iban") => {
                        Value::text("DE89370400440532013000")
                    }
                    "text" => {
                        let max = f.max_length.map_or(usize::MAX, |m| m as usize);
                        Value::Text("sample".chars().take(max).collect())
                    }
                    "longtext" => Value::text("a longer sample text"),
                    "number" => {
                        number_seq += 1;
                        Value::Int(number_seq)
                    }
                    "money" => Value::Int(12_345),
                    // The sample periods (2026-01-31) are closed by the walk below, and an entry
                    // dated in a closed period is frozen by its lock date (D77).
                    "date" if model == "accounting_move" => Value::text("2026-02-15"),
                    "date" => Value::text("2026-01-31"),
                    "datetime" => {
                        datetime_seq += 1;
                        Value::Text(format!("2026-01-31T{:02}:30:00Z", (9 + datetime_seq) % 24))
                    }
                    "decimal" => Value::Text(match f.scale.unwrap_or(0) {
                        0 => "1".to_string(),
                        n => format!("1.{}", "5".repeat(usize::from(n))),
                    }),
                    "bool" => Value::Bool(true),
                    "numeric" => Value::text("1.50"),
                    "json" => Value::map([("sample", Value::Bool(true))]),
                    "text_list" => Value::List(vec![Value::text("sample")]),
                    "select" => match state {
                        Some(s) if f.name == state_field(model) => Value::text(s),
                        _ => Value::text(f.options[0]),
                    },
                    // An optional unique reference (a bank line's settled item) stays empty: the
                    // shared sample record of its target could be named only once.
                    "ref" if f.unique && !f.required => continue,
                    "ref" => {
                        let to = f.to.expect("ref has a target");
                        if open.iter().any(|o| o == to) {
                            assert!(!f.required, "{model}.{} refers to itself", f.name);
                            continue;
                        }
                        Value::Text(self.record(to, open))
                    }
                    "image" | "file" => {
                        // A real upload through the blob service, as the package's own user.
                        let (ct, bytes) = if f.kind == "image" {
                            ("image/png", obop_media::fixtures::png(24, 16, 3))
                        } else {
                            ("application/pdf", b"%PDF-1.4 sample".to_vec())
                        };
                        let svc = self.app.dispatcher.blob_service().expect("blob service");
                        svc.set_upload_limit(1_000_000);
                        let target = format!("{model}.{}", f.name);
                        let who = if self.pkg_models.contains(model) {
                            &self.pkg_user
                        } else {
                            &self.admin
                        };
                        let info = svc
                            .upload(who, &target, ct, "sample", &bytes)
                            .unwrap_or_else(|e| panic!("{target}: upload {e:?}"));
                        Value::text(&info.id)
                    }
                    other => panic!("{model}.{}: unknown kind {other}", f.name),
                };
                m.insert(f.name.to_string(), v);
            }
            Value::Map(m)
        }

        /// A record of `model` in its first state, reused when already made.
        fn record(&mut self, model: &str, open: &mut Vec<String>) -> String {
            if let Some(id) = self.made.get(model) {
                return id.clone();
            }
            open.push(model.to_string());
            let input = self.input(model, None, open);
            open.pop();
            let id = self.create(model, input);
            self.made.insert(model.to_string(), id.clone());
            id
        }

        fn create(&self, model: &str, mut input: Value) -> String {
            // A signing link (and a link to the signed copy) is made by its own `create`, which mints the secret and takes only
            // the request: the sample (every field filled in) is written to the store instead.
            if model == "sign_link" || model == "sign_copy_link" {
                let Value::Map(mut fields) = input else {
                    unreachable!()
                };
                // The store takes canonical text only (D72); `create` would have made it so.
                for f in self.meta[model]
                    .fields
                    .iter()
                    .filter(|f| f.kind == "datetime")
                {
                    if let Some(Value::Text(t)) = fields.get_mut(f.name) {
                        *t = obop_values::datetime::canonical(t).unwrap();
                    }
                }
                return self.app.store.insert(model, fields).unwrap();
            }
            // The evidence fields of a signature request belong to the signer door; only an
            // administrator writes them by hand.
            // venue_bookings: end_minute must be greater than start_minute (end > start).
            if model == "venue_bookings_booking"
                && let Value::Map(m) = &mut input
            {
                m.insert("end_minute".to_string(), Value::Int(2));
            }
            let p = if self.pkg_models.contains(model) && model != "sign_request" {
                &self.pkg_user
            } else {
                &self.admin
            };
            let r = call(self.app, p, &format!("{model}.create"), input)
                .unwrap_or_else(|e| panic!("{model}.create failed: {e:?}"));
            id_of(&r)
        }

        /// A fresh record of `model` whose state starts as `state`. Written to the store
        /// directly: `create` only accepts the first state (D48).
        fn fresh(&mut self, model: &str, state: &str) -> String {
            let mut open = vec![model.to_string()];
            let Value::Map(mut fields) = self.input(model, Some(state), &mut open) else {
                unreachable!()
            };
            // The action `sign` is for a request that is not about a Document (a request about
            // one is signed at the door), and the actions are walked on these records: no
            // Document and no held copy (the sample's hash is allowed: it has a template).
            if model == "sign_request" {
                fields.remove("document_id");
                fields.remove("document_file");
            }
            // venue_bookings: end_minute must be greater than start_minute (end > start).
            if model == "venue_bookings_booking" {
                fields.insert("end_minute".to_string(), Value::Int(2));
            }
            let id = self.app.store.insert(model, fields).unwrap();
            // An entry is posted only with an amount (accounting 0.3.1): one balanced line.
            if model == "accounting_move" {
                let account = self.record("accounting_account", &mut Vec::new());
                let line = [
                    ("move_id", Value::text(&id)),
                    ("account_id", Value::text(&account)),
                    ("debit", Value::Int(100)),
                    ("credit", Value::Int(100)),
                ];
                let line = line.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
                self.app.store.insert("accounting_move_line", line).unwrap();
            }
            // A manufacturing order is confirmed only with a component (manufacturing 0.3.0).
            if model == "manufacturing_order" {
                let component = self.record("product", &mut Vec::new());
                let line = [
                    ("order_id", Value::text(&id)),
                    ("component_id", Value::text(&component)),
                    ("quantity", Value::Int(1)),
                ];
                let line = line.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
                self.app
                    .store
                    .insert("manufacturing_order_line", line)
                    .unwrap();
            }
            id
        }
    }

    fn state_of(app: &App, model: &str, id: &str) -> String {
        match app.store.field(model, id, &state_field(model)) {
            Some(Value::Text(t)) => t,
            other => panic!("{model} {id} has no state: {other:?}"),
        }
    }

    #[test]
    fn every_bundled_package_installs_and_every_model_and_action_works() {
        let app = App::new();
        let manifests = install_order(&app, all_manifests());
        assert!(manifests.len() >= 22);
        let admin = Principal::user("root", &[ADMIN_GROUP]);
        // One person walks every workflow here, so the expense claim the tester submits is
        // approved by the tester too (U7 refuses that unless the company allows it).
        call(
            &app,
            &admin,
            "expenses_setting.update",
            Value::map([("allow_self_approval", Value::Bool(true))]),
        )
        .unwrap();
        let mut seen_special = false;
        let mut seen_financial = false;

        for m in &manifests {
            let id = &m.module.id;
            app.installer
                .install(&Bundled.fetch(id).unwrap(), "marketplace", "test")
                .unwrap_or_else(|e| panic!("{id} did not install: {e}"));

            // The groups of the package and of the packages its effects reach into (a sale that
            // creates stock moves needs the right to make them; effects never elevate).
            let mut groups = m.groups();
            for other in &manifests {
                groups.extend(other.groups());
            }
            groups.sort();
            groups.dedup();
            let group_refs: Vec<&str> = groups.iter().map(String::as_str).collect();
            let user = Principal::user("tester", &group_refs);
            let visible = models_of(&app, &user);
            let admin_meta = models_of(&app, &admin);
            let pkg_models: BTreeSet<String> = m.model.iter().map(|x| x.name.clone()).collect();

            // The metadata of every field: described, classified, never personal data as `none`.
            for model in &m.model {
                let info = visible
                    .get(&model.name)
                    .unwrap_or_else(|| panic!("{} is not visible to its own groups", model.name));
                assert_eq!(info.fields.len(), model.field.len(), "{}", model.name);
                assert_eq!(info.actions.len(), model.action.len(), "{}", model.name);
                assert!(info.can_create && info.can_update, "{}", model.name);
                // D52: the metadata a client renders carries all six languages.
                for lang in ["de", "fr", "pl", "fi", "sv", "es"] {
                    assert!(info.labels.contains_key(lang), "{} {lang}", model.name);
                    assert!(
                        info.descriptions.contains_key(lang),
                        "{} {lang}",
                        model.name
                    );
                    for f in &info.fields {
                        let at = format!("{}.{} {lang}", model.name, f.name);
                        assert!(f.labels.contains_key(lang), "{at}");
                        assert!(f.descriptions.contains_key(lang), "{at}");
                        for o in &f.options {
                            assert!(f.option_labels[*o].contains_key(lang), "{at} {o}");
                        }
                    }
                    for a in &info.actions {
                        assert!(a.labels.contains_key(lang), "{} {lang}", a.id);
                        assert!(a.descriptions.contains_key(lang), "{} {lang}", a.id);
                    }
                }
                for f in &info.fields {
                    assert!(
                        !f.description.trim().is_empty(),
                        "{}.{}",
                        model.name,
                        f.name
                    );
                    assert!(
                        !(f.personal_data && f.class == "none"),
                        "{}.{} is personal data classed none",
                        model.name,
                        f.name
                    );
                    seen_special |= id == "hr" && f.class == "special_category";
                    seen_financial |= id == "hr" && f.class == "financial";
                }
                for a in &model.action {
                    let c = info
                        .actions
                        .iter()
                        .find(|c| c.id == format!("{}.{}", model.name, a.name))
                        .unwrap_or_else(|| panic!("{}.{} not exposed", model.name, a.name));
                    assert_eq!(c.needs_approval, a.approval, "{}.{}", model.name, a.name);
                }
            }

            let mut mk = Maker {
                app: &app,
                meta: admin_meta,
                pkg_models,
                pkg_user: user.clone(),
                admin: admin.clone(),
                made: HashMap::new(),
            };

            for model in &m.model {
                let name = model.name.as_str();
                // A record with every field filled in is accepted and can be read back.
                let rec = mk.record(name, &mut Vec::new());
                call(&app, &user, &format!("{name}.get"), by_id(&rec)).unwrap();
                let list = call(
                    &app,
                    &user,
                    &format!("{name}.list"),
                    Value::Map(Default::default()),
                )
                .unwrap();
                assert!(
                    matches!(list.value, Value::List(l) if !l.is_empty()),
                    "{name}"
                );
                // A required field cannot be left out (one the server does not fill in itself:
                // no D95 `default` or `fill_from`, and not a state that starts at its first option).
                if let Some(req) = model.field.iter().find(|f| {
                    f.required
                        && f.default.is_none()
                        && f.fill_from.is_none()
                        && !model.action.iter().any(|a| a.field == f.name)
                }) {
                    let Value::Map(mut input) = mk.input(name, None, &mut vec![name.to_string()])
                    else {
                        unreachable!()
                    };
                    input.remove(&req.name);
                    // The sample of a signature request carries the evidence fields, which only
                    // an administrator may write by hand (D92): the check is of the other rules.
                    let who = if name == "sign_request" {
                        &admin
                    } else {
                        &user
                    };
                    let e =
                        call(&app, who, &format!("{name}.create"), Value::Map(input)).unwrap_err();
                    assert!(
                        matches!(e, CallError::Handler(ref s) if s.contains("required")),
                        "{name}: {e:?}"
                    );
                }
                if model.action.is_empty() {
                    continue;
                }

                // Each action works from its `from` state and is refused out of order.
                for a in &model.action {
                    let from = a.from.as_deref().unwrap();
                    let cmd = format!("{name}.{}", a.name);
                    // Needs a Document with a PDF behind `document_id`, which a sample record
                    // here does not have; `sign_tests` runs it against real ones.
                    if cmd == "sign_request.send_document" {
                        continue;
                    }
                    let rec = mk.fresh(name, from);
                    call(&app, &user, &cmd, by_id(&rec)).unwrap();
                    assert_eq!(state_of(&app, name, &rec), a.to, "{cmd}");
                    assert!(call(&app, &user, &cmd, by_id(&rec)).is_err(), "{cmd} twice");
                    // Agents may only propose an action that needs approval.
                    let bot = Principal::agent("bot", &group_refs, &group_refs);
                    let again = mk.fresh(name, from);
                    let r = call(&app, &bot, &cmd, by_id(&again));
                    if a.approval {
                        assert!(
                            matches!(r, Err(CallError::ApprovalRequired { .. })),
                            "{cmd}"
                        );
                        assert_eq!(state_of(&app, name, &again), from, "{cmd} proposed only");
                    } else {
                        r.unwrap_or_else(|e| panic!("{cmd} for an agent: {e:?}"));
                    }
                }

                // The workflow, walked from its first state, ends where it should.
                let sf = state_field(name);
                let states = model.field.iter().find(|f| f.name == sf).unwrap();
                let mut now = states.options[0].clone();
                let rec = mk.fresh(name, &now);
                let mut visited = BTreeSet::from([now.clone()]);
                while let Some(a) = model
                    .action
                    .iter()
                    .find(|a| a.from.as_deref() == Some(now.as_str()) && !visited.contains(&a.to))
                {
                    call(&app, &user, &format!("{name}.{}", a.name), by_id(&rec)).unwrap();
                    now = a.to.clone();
                    visited.insert(now.clone());
                    assert_eq!(state_of(&app, name, &rec), now);
                }
                let want = FINAL_STATE
                    .iter()
                    .find(|(n, _)| *n == name)
                    .unwrap_or_else(|| panic!("no expected final state for {name}"))
                    .1;
                assert_eq!(now, want, "{name} workflow ends in {want}");

                // Governed state (D48): the same walk as a kanban drag, one `update` per step,
                // lands in the same place.
                let first = states.options[0].clone();
                let by_update = mk.fresh(name, &first);
                let mut now = first.clone();
                let mut visited = BTreeSet::from([now.clone()]);
                while let Some(a) = model
                    .action
                    .iter()
                    .find(|a| a.from.as_deref() == Some(now.as_str()) && !visited.contains(&a.to))
                {
                    call(
                        &app,
                        &user,
                        &format!("{name}.update"),
                        Value::map([
                            ("id", Value::text(&by_update)),
                            (sf.as_str(), Value::text(&a.to)),
                        ]),
                    )
                    .unwrap_or_else(|e| panic!("{name}: update to {} failed: {e:?}", a.to));
                    now = a.to.clone();
                    visited.insert(now.clone());
                    assert_eq!(state_of(&app, name, &by_update), now);
                }
                assert_eq!(now, want, "{name}: the walk by update ends in {want}");

                // Bypass attempts: a late state on create, and a jump no action allows.
                let late = states.options.last().unwrap().clone();
                if late != first {
                    let Value::Map(mut input) =
                        mk.input(name, Some(&late), &mut vec![name.to_string()])
                    else {
                        unreachable!()
                    };
                    input.insert(sf.clone(), Value::text(&late));
                    let who = if name == "sign_request" {
                        &admin
                    } else {
                        &user
                    };
                    let e =
                        call(&app, who, &format!("{name}.create"), Value::Map(input)).unwrap_err();
                    assert!(
                        matches!(e, CallError::Handler(ref s) if s.contains("starts as")),
                        "{name}: {e:?}"
                    );
                }
                let reachable: BTreeSet<&str> = model
                    .action
                    .iter()
                    .filter(|a| a.from.as_deref().is_none_or(|f| f == first))
                    .map(|a| a.to.as_str())
                    .collect();
                if let Some(jump) = states
                    .options
                    .iter()
                    .find(|o| **o != first && !reachable.contains(o.as_str()))
                {
                    let rec = mk.fresh(name, &first);
                    let e = call(
                        &app,
                        &user,
                        &format!("{name}.update"),
                        Value::map([("id", Value::text(&rec)), (sf.as_str(), Value::text(jump))]),
                    )
                    .unwrap_err();
                    assert!(
                        matches!(e, CallError::Handler(ref s) if s.contains("cannot change from")),
                        "{name}: {e:?}"
                    );
                    assert_eq!(state_of(&app, name, &rec), first);
                }
            }
        }

        // hr is classified strictly, and pay is hidden from those who only read the directory.
        assert!(seen_special && seen_financial);
        let reader = Principal::user("r", &["hr.user"]);
        let employee = &models_of(&app, &reader)["hr_employee"];
        let names: Vec<_> = employee.fields.iter().map(|f| f.name).collect();
        assert!(names.contains(&"name") && names.contains(&"work_email"));
        for hidden in [
            "salary",
            "national_id",
            "bank_iban",
            "health_note",
            "union_member",
        ] {
            assert!(
                !names.contains(&hidden),
                "{hidden} must need a stricter group"
            );
        }
        let manager = Principal::user("m", &["hr.user", "hr.manager"]);
        let names: Vec<_> = models_of(&app, &manager)["hr_employee"]
            .fields
            .iter()
            .map(|f| f.name)
            .collect();
        assert!(names.contains(&"salary") && !names.contains(&"health_note"));
    }

    #[test]
    fn platform_admin_uninstalls_and_reinstalls_every_package_without_losing_data() {
        let app = App::new();
        let admin = Principal::user("root", &[ADMIN_GROUP]);
        let manifests = install_order(&app, all_manifests());
        for m in &manifests {
            call(
                &app,
                &admin,
                "marketplace_listing.install",
                by_id(&m.module.id),
            )
            .unwrap();
        }
        // One record per model, made as admin (who holds every group).
        let mut mk = Maker {
            app: &app,
            meta: models_of(&app, &admin),
            pkg_models: BTreeSet::new(),
            pkg_user: admin.clone(),
            admin: admin.clone(),
            made: HashMap::new(),
        };
        let mut counts = Vec::new();
        for m in &manifests {
            for model in &m.model {
                mk.record(&model.name, &mut Vec::new());
                counts.push((model.name.clone(), app.store.count(&model.name)));
            }
        }
        assert!(counts.iter().all(|(_, n)| *n >= 1));

        // A package other packages depend on cannot be removed first.
        assert!(
            manifests
                .iter()
                .any(|m| m.dependency_ids().contains(&"projects".to_string()))
        );
        assert!(call(&app, &admin, "module.uninstall", by_id("projects")).is_err());
        assert!(app.dispatcher.has_model("projects_task"));
        // The same holds for the packages that refer to people and to other apps.
        for (dep, model) in [("hr", "hr_employee"), ("accounting", "accounting_move")] {
            if manifests
                .iter()
                .any(|m| m.dependency_ids().contains(&dep.to_string()))
            {
                assert!(
                    call(&app, &admin, "module.uninstall", by_id(dep)).is_err(),
                    "{dep}"
                );
                assert!(app.dispatcher.has_model(model), "{dep} still installed");
            }
        }

        for m in manifests.iter().rev() {
            call(&app, &admin, "module.uninstall", by_id(&m.module.id))
                .unwrap_or_else(|e| panic!("uninstall {}: {e:?}", m.module.id));
            for model in &m.model {
                assert!(!app.dispatcher.has_model(&model.name), "{}", model.name);
            }
        }
        for m in &manifests {
            call(
                &app,
                &admin,
                "marketplace_listing.install",
                by_id(&m.module.id),
            )
            .unwrap();
            for model in &m.model {
                let want = counts.iter().find(|(n, _)| *n == model.name).unwrap().1;
                assert_eq!(
                    app.store.count(&model.name),
                    want,
                    "{} data kept",
                    model.name
                );
                let list = call(
                    &app,
                    &admin,
                    &format!("{}.list", model.name),
                    Value::Map(Default::default()),
                )
                .unwrap();
                assert!(matches!(list.value, Value::List(l) if l.len() == want));
            }
        }
    }

    /// The apps the landing page promises are all in the catalogue.
    #[test]
    fn the_promised_apps_are_all_bundled() {
        let ids: BTreeSet<String> = all_manifests().into_iter().map(|m| m.module.id).collect();
        for id in [
            "accounting",
            "planning",
            "field_service",
            "pos",
            "ecommerce",
            "website",
            "email_marketing",
            "sign",
            "dashboards",
            "knowledge",
        ] {
            assert!(ids.contains(id), "{id} is missing from packages/");
        }
    }

    /// Money-moving or irreversible steps of the new apps need an approval and the stricter
    /// group, so a plain user of the app cannot take them.
    #[test]
    fn new_apps_separate_duties_on_the_steps_that_matter() {
        let app = App::new();
        let admin = Principal::user("root", &[ADMIN_GROUP]);
        for m in install_order(&app, all_manifests()) {
            app.installer
                .install(&Bundled.fetch(&m.module.id).unwrap(), "marketplace", "test")
                .unwrap();
        }
        let mut mk = Maker {
            app: &app,
            meta: models_of(&app, &admin),
            pkg_models: BTreeSet::new(),
            pkg_user: admin.clone(),
            admin: admin.clone(),
            made: HashMap::new(),
        };
        for (model, action, from, group) in [
            ("accounting_move", "post", "draft", "accounting.approver"),
            ("accounting_period", "close", "open", "accounting.approver"),
            (
                "accounting_fiscal_year",
                "close",
                "open",
                "accounting.approver",
            ),
            ("pos_order", "refund", "paid", "pos.manager"),
            ("pos_session", "close", "open", "pos.manager"),
            ("ecommerce_order", "refund", "paid", "ecommerce.manager"),
            (
                "email_marketing_campaign",
                "send",
                "scheduled",
                "email_marketing.manager",
            ),
        ] {
            let prefix = group.split_once('.').unwrap().0;
            let user_group = format!("{prefix}.user");
            let plain = Principal::user("u", &[user_group.as_str()]);
            let rec = mk.fresh(model, from);
            let cmd = format!("{model}.{action}");
            let denied = call(&app, &plain, &cmd, by_id(&rec));
            assert!(
                matches!(denied, Err(CallError::Forbidden(_))),
                "{cmd} must need {group}: {denied:?}"
            );
            assert_eq!(
                state_of(&app, model, &rec),
                from,
                "{cmd} refused, state unchanged"
            );
            // The action's own group is enough: a D95 `set` effect that stamps the record the
            // action runs on is part of the action, not a write under the model's write group.
            let allowed = Principal::user("a", &[group]);
            call(&app, &allowed, &cmd, by_id(&rec)).unwrap_or_else(|e| panic!("{cmd}: {e:?}"));
        }
    }

    /// An `update` that moves a governed field runs the action it implies with the fields that
    /// action needs (D95 `needs`) taken from the same call: one call is enough for an agent.
    #[test]
    fn an_update_that_moves_the_state_gives_the_action_what_it_needs() {
        let app = App::new();
        let admin = Principal::user("root", &[ADMIN_GROUP]);
        for m in install_order(&app, all_manifests()) {
            app.installer
                .install(&Bundled.fetch(&m.module.id).unwrap(), "marketplace", "test")
                .unwrap();
        }
        let mut mk = Maker {
            app: &app,
            meta: models_of(&app, &admin),
            pkg_models: BTreeSet::new(),
            pkg_user: admin.clone(),
            admin: admin.clone(),
            made: HashMap::new(),
        };
        let rec = mk.fresh("helpdesk_ticket", "in_progress");
        let mut fields = BTreeMap::new();
        fields.insert("id".to_string(), Value::text(&rec));
        fields.insert("state".to_string(), Value::text("resolved"));
        fields.insert("resolution".to_string(), Value::text("New toner"));
        call(&app, &admin, "helpdesk_ticket.update", Value::Map(fields))
            .unwrap_or_else(|e| panic!("update with the needs: {e:?}"));
        assert_eq!(state_of(&app, "helpdesk_ticket", &rec), "resolved");
        assert_eq!(
            app.store.field("helpdesk_ticket", &rec, "resolution"),
            Some(Value::text("New toner"))
        );
    }

    /// A dashboard and its widgets round-trip with the documented schema, and a widget kind or
    /// aggregate outside the documented lists is refused.
    #[test]
    fn dashboard_widgets_follow_the_documented_schema() {
        let app = App::new();
        let admin = Principal::user("root", &[ADMIN_GROUP]);
        app.installer
            .install(&Bundled.fetch("dashboards").unwrap(), "marketplace", "test")
            .unwrap();
        let board = call(
            &app,
            &admin,
            "dashboards_dashboard.create",
            Value::map([
                ("title", Value::text("Sales overview")),
                ("owner", Value::text("Ada")),
            ]),
        )
        .unwrap();
        let widget = |kind: &str, aggregate: &str| {
            call(
                &app,
                &admin,
                "dashboards_widget.create",
                Value::map([
                    ("dashboard_id", Value::Text(id_of(&board))),
                    ("title", Value::text("Paid orders")),
                    ("kind", Value::text(kind)),
                    ("model_name", Value::text("sale_order")),
                    ("measure_field", Value::text("total")),
                    ("aggregate", Value::text(aggregate)),
                    ("group_by", Value::text("state")),
                    ("filter", Value::text("{\"state\":\"paid\"}")),
                    ("position", Value::Int(1)),
                ]),
            )
        };
        for kind in ["kpi", "bar", "line", "pie", "table"] {
            widget(kind, "sum").unwrap_or_else(|e| panic!("{kind}: {e:?}"));
        }
        assert!(widget("kpi", "count").is_ok());
        assert!(widget("gauge", "sum").is_err());
        assert!(widget("kpi", "average").is_err());
        // dashboards 0.4.0 (K1): the period of a dated split is one of the server's buckets.
        let period = |p: &str| {
            call(
                &app,
                &admin,
                "dashboards_widget.create",
                Value::map([
                    ("dashboard_id", Value::Text(id_of(&board))),
                    ("title", Value::text("Orders per ISO week")),
                    ("kind", Value::text("line")),
                    ("model_name", Value::text("sale_order")),
                    ("aggregate", Value::text("count")),
                    ("group_by", Value::text("date_order")),
                    ("period", Value::text(p)),
                ]),
            )
        };
        for p in ["day", "week", "iso_week", "month", "year"] {
            period(p).unwrap_or_else(|e| panic!("{p}: {e:?}"));
        }
        assert!(period("fortnight").is_err());
    }

    /// The tutorial module of docs/MODULES.md installs, upgrades and fails exactly as the
    /// document says. Keep the error strings here in step with the table in that document.
    #[test]
    fn the_tutorial_module_and_its_documented_errors_are_real() {
        const ASSETS: &str = include_str!("../../../docs/modules/assets.toml");
        let app = App::new();
        let info = app.installer.install(ASSETS, "upload", "test").unwrap();
        assert_eq!(info.models, ["assets_category", "assets_asset"]);
        assert_eq!(info.groups, ["assets.manager", "assets.user"]);
        let again = app.installer.install(ASSETS, "upload", "test").unwrap_err();
        assert!(again.contains("is already installed"), "{again}");
        let v2 = ASSETS.replace("version = \"0.1.0\"", "version = \"0.2.0\"");
        assert_eq!(
            app.installer
                .install(&v2, "upload", "test")
                .unwrap()
                .version,
            "0.2.0"
        );
        let older = ASSETS.replace("version = \"0.1.0\"", "version = \"0.1.5\"");
        assert!(app.installer.install(&older, "upload", "test").is_err());

        // The purchase price needs assets.manager; the holder is personal data.
        let staff = Principal::user("s", &["assets.user"]);
        let names: Vec<_> = models_of(&app, &staff)["assets_asset"]
            .fields
            .iter()
            .map(|f| f.name)
            .collect();
        assert!(names.contains(&"tag") && !names.contains(&"purchase_price"));

        // Parse and gate errors quoted in the manifest reference.
        let parse = |t: &str| Manifest::parse(t).and_then(|m| m.to_module().map(|_| ()));
        for (from, to, want) in [
            ("id = \"assets\"", "id = \"Assets\"", "module id"),
            (
                "version = \"0.1.0\"",
                "version = \"1.0\"",
                "version must look like 1.2.3",
            ),
            (
                "name = \"assets_category\"",
                "name = \"category\"",
                "must be \"assets\" or start with \"assets_\"",
            ),
            ("assets.manager", "managers", "must look like module.role"),
            (
                "class = \"internal\"",
                "class = \"bogus\"",
                "unknown data class",
            ),
            (
                "class = \"internal\"\n  personal_data = true",
                "class = \"none\"\n  personal_data = true",
                "personal data cannot be classed `none`",
            ),
            (
                "to = \"assets_category\"",
                "to = \"assets_ghost\"",
                "which this package does not declare",
            ),
            ("kind = \"money\"", "kind = \"float\"", "unknown kind"),
            (
                "kind = \"money\"",
                "kind = \"money\"\n  options = [\"a\"]",
                "options are only valid",
            ),
            (
                "to = \"assigned\"",
                "to = \"lost\"",
                "is not one of the options of state",
            ),
            (
                "field = \"state\"\n  from = \"in_stock\"\n  to = \"assigned\"",
                "field = \"status\"\n  from = \"in_stock\"\n  to = \"assigned\"",
                "acts on undeclared field",
            ),
            ("name = \"assign\"", "name = \"create\"", "bad action name"),
            (
                "description = \"Category name\"",
                "description = \"\"",
                "field has no description",
            ),
            (
                "author = \"Example Ltd\"",
                "author = \"x\"\nnetwork_destinations = [\"a.example\"]",
                "may not declare network destinations",
            ),
            (
                "author = \"Example Ltd\"",
                "author = \"x\"\nbogus = 1",
                "invalid obop.toml",
            ),
            (
                "name = \"tag\"",
                "name = \"id\"",
                "bad or repeated field name",
            ),
        ] {
            assert!(ASSETS.contains(from), "fixture lost {from:?}");
            let e = parse(&ASSETS.replacen(from, to, 1)).unwrap_err();
            assert!(e.contains(want), "{from:?} -> {to:?}: {e}");
        }

        // Install-time errors.
        let app = App::new();
        let e = app
            .installer
            .install(
                &ASSETS.replace("base = \"^0.2\"", "ghost = \"*\""),
                "upload",
                "t",
            )
            .unwrap_err();
        assert!(
            e.contains("needs ghost *, which is not installed and not offered by the marketplace"),
            "{e}"
        );
        let e = app
            .installer
            .install(
                &ASSETS.replace("to = \"party\"", "to = \"ghost_model\""),
                "upload",
                "t",
            )
            .unwrap_err();
        assert!(
            e.contains("refers to model ghost_model, which no dependency of assets provides"),
            "{e}"
        );
        let e = app
            .installer
            .install(
                &ASSETS.replace("id = \"assets\"", "id = \"base\""),
                "upload",
                "t",
            )
            .unwrap_err();
        assert!(!e.is_empty());
    }

    const LANGS: [&str; 6] = ["de", "fr", "pl", "fi", "sv", "es"];

    fn labels_dir() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/labels")
    }

    /// D52 completeness: every bundled package and every built-in module has every name,
    /// description, field label, option and action translated in all six languages. A value
    /// identical to the English source fails unless allow-listed (`packages/labels/identical.json`
    /// for acronyms and international words, `packages/labels/<lang>/identical.json` per language).
    #[test]
    fn every_bundled_package_and_builtin_module_is_translated_in_all_six_languages() {
        let app = App::new();
        let mut modules: Vec<obop_registry::Module> = app.modules.clone();
        for m in all_manifests() {
            modules.push(m.to_module().unwrap());
        }
        assert!(modules.len() >= 29, "{}", modules.len());
        let mut problems = Vec::new();
        for module in &modules {
            for lang in LANGS {
                let allow = obop_pkg::files::allow_list(&labels_dir(), lang);
                for p in
                    obop_registry::template::incomplete(module, &module.translations, lang, &allow)
                {
                    problems.push(format!("{}: {p}", module.id));
                }
            }
        }
        assert!(
            problems.is_empty(),
            "{} untranslated texts, first: {:#?}",
            problems.len(),
            &problems[..problems.len().min(25)]
        );
    }

    /// The label files, status files and allow-lists form one consistent set: a file per module
    /// and language, a status entry for each, no file for a module that does not exist, and a
    /// bundled package that stays under the manifest size limit with all its labels.
    #[test]
    fn label_files_and_status_files_cover_exactly_the_shipped_modules() {
        let app = App::new();
        let mut ids: Vec<String> = app.modules.iter().map(|m| m.id.clone()).collect();
        ids.extend(all_manifests().into_iter().map(|m| m.module.id));
        ids.sort();
        for lang in LANGS {
            let dir = labels_dir().join(lang);
            let mut files: Vec<String> = std::fs::read_dir(&dir)
                .unwrap()
                .filter_map(|e| e.ok())
                .filter_map(|e| {
                    let n = e.file_name().to_string_lossy().to_string();
                    n.strip_suffix(".toml").map(String::from)
                })
                .collect();
            files.sort();
            assert_eq!(files, ids, "{lang}: one labels file per module");
            let status: BTreeMap<String, String> =
                serde_json::from_str(&std::fs::read_to_string(dir.join("status.json")).unwrap())
                    .unwrap();
            assert_eq!(status.keys().cloned().collect::<Vec<_>>(), ids, "{lang}");
            assert!(
                status
                    .values()
                    .all(|v| v == "machine-drafted" || v == "reviewed"),
                "{lang}: {status:?}"
            );
            let allow: Vec<String> =
                serde_json::from_str(&std::fs::read_to_string(dir.join("identical.json")).unwrap())
                    .unwrap();
            let mut sorted = allow.clone();
            sorted.sort();
            sorted.dedup();
            assert_eq!(allow, sorted, "{lang}: identical.json is sorted and unique");
        }
        for l in Bundled.list().unwrap() {
            let text = Bundled.fetch(&l.id).unwrap();
            assert!(
                text.len() <= obop_pkg::manifest::MAX_BYTES,
                "{} with all its labels is {} bytes",
                l.id,
                text.len()
            );
        }
    }

    /// Every language file validates on its own against its package, the way a translator runs
    /// `obop modules check --complete packages/labels/<lang>/<id>.toml`.
    #[test]
    fn every_label_file_passes_the_check_command() {
        let root = labels_dir();
        let mut files = Vec::new();
        for lang in LANGS {
            for e in std::fs::read_dir(root.join(lang)).unwrap() {
                let p = e.unwrap().path();
                if p.extension().is_some_and(|x| x == "toml") {
                    files.push(p.to_string_lossy().to_string());
                }
            }
        }
        assert_eq!(files.len(), 6 * 37);
        let refs: Vec<&str> = files.iter().map(String::as_str).collect();
        assert!(modules_check_files(&refs, true).is_ok());
    }

    #[test]
    fn label_checks_report_missing_wrong_and_english_entries() {
        // A directory of this run's own, removed when the test ends (after the stores are closed).
        let _guard = obop_storage::testing::TempPath::dir("obop-labels");
        let dir = _guard.path().to_path_buf();
        let ldir = dir.join("labels").join("de");
        std::fs::create_dir_all(&ldir).unwrap();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        std::fs::copy(root.join("packages/fleet.toml"), dir.join("fleet.toml")).unwrap();
        let file = ldir.join("fleet.toml");
        let path = file.to_string_lossy().to_string();
        let builtin = App::new().modules;
        let check = |text: &str, complete: bool| {
            std::fs::write(&file, text).unwrap();
            match obop_pkg::files::read_source(&file).unwrap() {
                obop_pkg::files::Source::Labels {
                    stem,
                    text,
                    manifest,
                    allow,
                } => obop_pkg::files::check_labels_source(
                    &stem,
                    &text,
                    manifest.as_deref(),
                    &allow,
                    complete,
                    &builtin,
                ),
                _ => panic!("not a labels file"),
            }
        };
        // A partial file is fine until completeness is asked for.
        let partial = "[labels.de.module]\nname = \"Fuhrpark\"\n";
        assert!(check(partial, false).is_empty());
        let incomplete = check(partial, true);
        assert!(
            incomplete
                .iter()
                .any(|e| e.contains("fleet_vehicle.plate.label (de): missing"))
        );
        // A typo in a key is an error with the path.
        let typo = "[labels.de.model.fleet_vehicle.field.plat]\nlabel = \"Kennzeichen\"\n";
        assert!(check(typo, false)[0].contains("no field \"plat\""));
        // A value left in English is reported once complete.
        let english = obop_pkg::files::template_for("fleet", "de", &builtin).unwrap();
        let e = check(&english, true);
        assert!(
            e.iter().any(|x| x.contains("identical to English")),
            "{e:?}"
        );
        // The shared allow-list is read from labels/identical.json next to the language folders.
        std::fs::write(dir.join("labels").join("identical.json"), "[\"Fleet\"]").unwrap();
        let e = check(&english, true);
        assert!(!e.iter().any(|x| x.starts_with("module.name")), "{e:?}");
        // Whole-file check through the CLI entry point reports a bad file as failure.
        std::fs::write(&file, typo).unwrap();
        assert!(modules_check_files(&[&path], false).is_err());
    }
}
