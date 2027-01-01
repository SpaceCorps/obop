pub const USAGE: &str = "usage: obop <command>
  --version                                     the name, the core version and the commit the build was made from: obop 0.2.7 (abcdef012345)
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
  admin sso google status | clear               Sign in with Google (D125): show the client and the connected accounts, or remove
                                                the client
  admin sso google configure --client-id ID [--secret-stdin] [--domains LIST] [--enabled|--disabled]
                                                set the Google OAuth client (secret from stdin); LIST limits it to Google Workspace
                                                domains, - allows every connected account
  admin sso google bind USER EMAIL | unbind USER
                                                connect an existing account to a person's Google address, or disconnect it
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
  business export --output PATH.tar [--wait]    save a private, unencrypted archive with a recent personal session and api.export_owner
  business verify PATH.tar                      verify the file digests offline, without extracting anything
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
                                                verified backup, its off-host copy and its drill; the storage-encryption attestation;
                                                with OBOP_BLOB_STORE=s3://BUCKET (or gdrive://...) that uploaded files can be kept there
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
  platform delete-account EMAIL [--yes] [--db URL]
                                                delete an account of the control plane for good, with its instances and their data;
                                                without --yes it only says what would go. The running control plane takes the
                                                instances down first, then the account goes; run it again to see what is left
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
                                                OAuth redirects use; OBOP_CONNECTORS_ALLOW_LOOPBACK=1 allows loopback targets (tests only);
                                                OBOP_CONNECTORS_OUTBOUND=off stops mail, webhooks and connections of this server
  site seed                                     fill an empty instance with an invented demo shop and blog
  site set KEY VALUE | site show                set or list the site settings (title, accent, default_lang ...)
  mcp [--token TOKEN]                           MCP server on stdio (token or OBOP_TOKEN)
  import oas --from OAS.db [--documents DIR] [--dry-run] [--post] [--drafts] [--only LIST]
      [--default-account-types | --account-types FILE] [--allow-broken-chain] [--db URL] [--token TOKEN]
                                                import an open-accounting-sweden SQLite file (docs/spec/accounting-se.md 5): company,
                                                accounts, vouchers with entries (drafts, original series and number in `reference`),
                                                customers, receipts (SHA-256 checked), projects and tracked time. --post also closes the
                                                issued invoices under their own numbers and runs the real post action as you
                                                (needs accounting.approver; an agent is refused) in OAS order and checks the trial
                                                balance against OAS. --drafts carries the unapproved ledger drafts as draft entries of
                                                journal OASDRAFT, never posted. --only invoices,drafts writes just these into an instance
                                                that has the books already (imported another way, as with `sie import`): accounts are matched
                                                by code and no voucher, account, company, project, time or document is written; invoices need
                                                --post and are linked to their voucher's entry when obop holds the same one. --dry-run lists
                                                what would happen and every skipped table; a re-run only adds what is missing. CLI-only
                                                operator command
  e_document validate FILE                      check an e-invoice file (XRechnung or Peppol BIS Billing 3.0, in UBL or CII): lists the
                                                errors and warnings and the rules that were checked (not yet every rule of EN 16931).
                                                No database, no token; exit code 1 when there are errors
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
  login --url https://HOST [--user NAME] [--as-me | --token-stdin | --chat-access read|continue]
                                                --chat-access grants only chat history, with follow-ups for continue.
                                                Sign in to a running instance. Stores a scoped agent token
                                                (--as-me keeps your own session). Then `whoami`, `logout`,
                                                `remote commands [TEXT]` and `remote call MODEL COMMAND KEY=VALUE`
  upload FILE [--field MODEL.FIELD [--record ID]] [--content-type TYPE] [--url URL] [--token TOKEN]
                                                store FILE as an upload for the image or file field MODEL.FIELD, with the checks of
                                                POST /api/blobs (type, size, the groups of the field), and print its id, type, size
                                                and SHA-256 as JSON; --record ID then sets that field of the record (the `update`
                                                command, as you). The type is taken from the file name unless --content-type says it.
                                                With --url https://HOST (or OBOP_URL) the file goes to that running instance over
                                                its REST API, not into the database of --db. An upload that no record takes is
                                                removed after a day. Without --field the file is filed in Documents
  remote upload FILE... [--field MODEL.FIELD [--record ID]] [--content-type TYPE]
                                                upload to the instance of `login`; without --field each file becomes a document
global options
  --db URL              sqlite://obop.db (default, local), postgres://user:pass@host/db, memory:
                        (or OBOP_DATABASE_URL)
  --demo                add fake demo data (done automatically for an empty SQLite database)
  --dev-auth            use the fixed dev tokens dev-admin, dev-sales, dev-agent (localhost only)";
