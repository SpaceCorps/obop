# Instances of an older release

What obop 0.2.3 left behind after real use, so that a test can start today's program on it without the old program. 0.2.3 is the last release before the assistant (`ai`) and the file places (`files`). `crates/obop/tests/upgrade.rs` opens a copy of each database, restores the backup and looks at the result over HTTP; docs/DEPLOY.md, "Coming from 0.2.3 or older", tells operators what it holds.

| File | What it is |
|---|---|
| `v0.2.3-sqlite.dat` | The SQLite database, as `fill.sh` left it |
| `v0.2.3-sqlite.json` | What was put in: ids, settings, the second factor, tokens |
| `v0.2.3-postgres.sql`, `v0.2.3-postgres.json` | The same on PostgreSQL, as a dump |
| `v0.2.3-backup.obbk`, `v0.2.3-backup.obbk.manifest.json` | A sealed backup of the SQLite database, made by 0.2.3 |
| `v0.2.3-ai-packages.sql` | Three packages of a customer with their records, to be put on top of the SQLite database: `ai` and `ai_message`, whose names 0.2.4 took for the assistant, and `stable`, which needs `ai` |
| `fill.sh` | The script that filled both, over the command line and the HTTP API of the old program |
| `toolbox.toml` | A package that a customer wrote, installed by the script |

Everything in here is invented. The passwords, tokens and keys were made for these files and open nothing else, so they may be read and copied.

In the instance: eight people (an administrator with a second factor, a disabled one, one who left, one with a temporary password, others with few rights), records in ten apps (five built in, five of the six bundled packages it has) and in the customer's own package, an uploaded file, settings with a theme, two agent tokens, a service account with a key, and two proposals of agents that wait for a person.

**What ends with time.** The sessions ended 12 hours after the files were made, the proposals end after 7 days and the service key after 180 days, so the tests do not ask about them. They were tried by hand on the day (2026-12-24): all of them worked in the new version.

## Making them again, or for another release

Build the old release from its tag in a worktree of its own, and give the script an empty database. It needs `curl`, `jq` and `openssl`.

```sh
fill.sh OLD_OBOP sqlite:///tmp/old.db facts.json
sqlite3 /tmp/old.db 'PRAGMA wal_checkpoint(TRUNCATE)'                       # v0.2.3-sqlite.dat
OBOP_SECRET_KEY=$(jq -r .secret_key facts.json) \
  OLD_OBOP backup --db sqlite:///tmp/old.db --out old.obbk --encrypted      # v0.2.3-backup.obbk, with its manifest

fill.sh OLD_OBOP postgres://USER:PASSWORD@HOST/EMPTY_DATABASE facts-pg.json
pg_dump --no-owner --no-acl --inserts EMPTY_DATABASE                        # v0.2.3-postgres.sql
```

`v0.2.3-ai-packages.sql` holds the rows that were new after the three packages were installed with 0.2.3 (`obop modules install`, their manifests are in the file) and a few records were made over its HTTP API.

Two kinds of lines are taken out of the dump, so that a test can send it through a driver and to an older server: `\restrict` and `\unrestrict`, and `SET transaction_timeout`. The two session tokens are taken out of the JSON files.
