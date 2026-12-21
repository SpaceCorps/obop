---
title: "obop backups, restore drills and migration gates for self-hosting"
description: "How obop protects a self-hosted database: sealed backups, an off-host copy, restore drills, and a migration that refuses to run without a backup and a rehearsal."
date: "2026-12-19"
author: "obop"
---

Backups for a self-hosted obop instance are a loop, not a single command: take a sealed copy, prove it, move it off the host, and restore it on a schedule to see that it works. This post explains each step with the commands from the operator guide, then shows how the same machinery guards a schema migration, and says plainly what is not built. The facts come from the deployment guide, the recovery runbook and the migration crate in the repository.

## What does an obop backup contain?

`obop backup` writes a consistent logical copy of every record while the server keeps running. It reads from one snapshot, a batch at a time, so a large database never sits in memory. The result is a gzip stream of JSON Lines plus a manifest with checksums, the schema version, the obop version and the id of the database it came from. Uploaded files follow the records. The [deployment guide](https://github.com/SpaceCorps/obop/blob/main/docs/DEPLOY.md) lists what is not in it: sessions, pending approval plans and rate-limit counters.

```bash
obop backup --db postgres://... --out /backups/
obop backup verify /backups/nightly.obbk
obop restore --db postgres://.../new --from FILE --dry-run
obop restore --db postgres://.../new --from FILE
```

A restore goes into an empty database unless you pass `--force`, and it writes the records in one transaction, so a failure leaves the target as it was. A backup also moves between SQLite and PostgreSQL, which is how you move a local trial to a real server. The [CLI reference](/docs/reference/cli/) and the [self-hosting reference](/docs/reference/self-hosting/) list the commands, and the post on [self-hosting obop with Docker and PostgreSQL](/blog/self-hosting-obop-docker-postgresql/) shows the first setup.

<figure style="margin:1.5rem 0">
<img src="/blog/backups-restore-and-migrations/docs-self-hosting-page.png" alt="Screenshot of the self-hosting reference page of the obop documentation, captured from a local build of the site." width="1100" height="800" loading="lazy" style="max-width:100%;height:auto">
<figcaption>The self-hosting reference, captured from a local build of the site. A real page, not a design preview.</figcaption>
</figure>

## Why should a backup be sealed?

If a key is configured, the backup is sealed: the stream is encrypted with ChaCha20-Poly1305, defined in [RFC 8439](https://www.rfc-editor.org/rfc/rfc8439), in 64 KiB chunks under a random key per backup. Every chunk is authenticated, and so are the order and the length, so a truncated or edited file fails. The manifest carries an HMAC ([RFC 2104](https://www.rfc-editor.org/rfc/rfc2104) describes the construction), so the file also proves who wrote it. A plain backup only has checksums. Where a key is configured, a plain backup is refused by `verify`, `restore` and `drill` with the code `backup_not_sealed` and exit status 4, unless you pass `--allow-plain`.

The key is `OBOP_BACKUP_KEY`, 64 hex digits from `openssl rand -hex 32`, or the server key `OBOP_SECRET_KEY` if you set no separate one. The guide is blunt about the cost: if the backup key is lost, every backup sealed with it is unreadable, and there is no backdoor. Keep it in a secret store, in at least two places, never on the backup volume. Copy the manifest with the data file, because a sealed file without its manifest cannot be restored.

## How do scheduled backups and the off-host copy work?

`obop backup run` is the whole job once, suited to cron, and `obop serve` can run it on a timer. It writes the backup, reads it back and authenticates it, records it in the database, copies it to every sink and proves each copy by comparing a SHA-256, then applies retention.

```bash
obop backup run --db postgres://... --out /var/backups/obop --copy-to /mnt/offsite
OBOP_BACKUP_DIR=/var/backups/obop OBOP_BACKUP_SCHEDULE=24h OBOP_BACKUP_COPY_DIR=/mnt/offsite obop serve ...
```

The schedule must be at least five minutes. The default retention is 35 daily and 12 monthly backups, with a maximum age of 400 days. The guide asks you to put that in your privacy notice, because it bounds how long erased data survives in scheduled backups. A copy counts only if it was read back and its hash matched, and copies are write-once.

Be clear about one limit. The off-host copy is a directory: a mounted share, a second disk, or an object store mounted with a tool such as rclone. An S3-compatible uploader is not built. Alerts are written as [Prometheus](https://prometheus.io/docs/alerting/latest/overview/) rules over metrics such as `obop_backup_age_seconds`, but the guide says they were not run against a real Prometheus.

<figure style="margin:1.5rem 0">
<img src="/blog/backups-restore-and-migrations/diagram-backup-copy-drill.png" alt="Diagram, not a screenshot: obop backup run, then verify, then a copy off the host, then obop drill, with notes about the key and about obop storage check." width="1100" height="420" loading="lazy" style="max-width:100%;height:auto">
<figcaption>A diagram of the backup loop, based on the deployment guide. It is not a screenshot.</figcaption>
</figure>

## What does a restore drill prove?

A backup you have not restored is not a backup. `obop drill FILE` restores into a scratch database and checks the copy: the backup verifies, the records per model match the manifest, and a SHA-256 over every restored record in order equals the backup's record digest. `src/deploy/restore-drill.sh` does the same on a scratch PostgreSQL database and then starts a server on the copy. With `--record-in`, the result, including the measured recovery time, is stored in your real database.

```bash
OBOP_BACKUP_KEY=... OBOP_SECRET_KEY=... DRILL_RECORD_IN=postgres://.../live \
  src/deploy/restore-drill.sh /backups/nightly.obbk
```

`obop storage check` reads those records and fails when the newest passed drill is older than 35 days. The [recovery runbook](https://github.com/SpaceCorps/obop/blob/main/docs/RUNBOOK-RECOVERY.md) sets a rhythm: a logical restore monthly, a point-in-time drill quarterly, and a loss-of-primary drill twice a year, plus failure injection, where a wrong key, a plain copy and a corrupt copy must each fail the drill loudly. It does not promise numbers. The recovery point and time are yours to measure on your data and hardware, and the runbook says none was measured against a managed PostgreSQL service.

## What about point-in-time recovery?

A nightly logical backup can lose a day. For minutes instead, PostgreSQL needs [continuous archiving](https://www.postgresql.org/docs/current/continuous-archiving.html) of its write-ahead log. obop does not run that. You configure `archive_mode`, an archive command and `archive_timeout`, for example with [pgBackRest](https://pgbackrest.org/), and `obop storage check` tells you when the settings or the evidence do not support the promise. It looks at `wal_level`, the archiver status, data checksums and TLS.

The roadmap is honest here too: point-in-time recovery is PostgreSQL's job, and it has not been tried on Sliplane. If you want a talk on what pgBackRest can and cannot do, [Stefan Fercot's "What can't pgBackRest do for you?" from PGConf.EU 2023](https://www.youtube.com/watch?v=MvRAQnXEnKc) on the PostgreSQL Europe channel is a good one.

## How do migration gates protect an upgrade?

The schema version lives in the database, and each change is a numbered step in the [obop-migrate crate](https://github.com/SpaceCorps/obop/tree/main/src/crates/kernel/obop-migrate). Every step that runs leaves a row in a ledger with the SHA-256 of its definition, written in the same transaction. A server refuses a database that is newer than itself, so there is no downgrade.

With steps pending, `obop migrate run` on PostgreSQL is strict. It refuses unless a verified backup of this database, no older than 24 hours, exists; a stored plan from `obop migrate plan` matches this exact state; there is room on disk, confirmed with `--disk-ok`; and a rehearsal of the same plan passed in a scratch database. A step that locks a table for more than a second fails the rehearsal. With WAL archiving on, the run also creates a named restore point, `pre-migration-<version>`, so you can recover to just before it.

```bash
obop migrate plan --db URL
obop migrate rehearse --from BACKUP --out receipt.json
obop migrate run --db URL --disk-ok
```

<figure style="margin:1.5rem 0">
<img src="/blog/backups-restore-and-migrations/docs-cli-reference-page.png" alt="Screenshot of the command line reference page of the obop documentation, captured from a local build of the site." width="1100" height="800" loading="lazy" style="max-width:100%;height:auto">
<figcaption>The CLI reference, captured from a local build of the site. A real page, not a design preview.</figcaption>
</figure>

Rollback is a restore: `obop migrate rollback --from BACKUP --reason "..." --yes` replaces the database with the backup and records the reason in the ledger. Module updates that rewrite records take the same backup first, as described in the post on [writing a module manifest](/blog/writing-an-obop-module-manifest/).

## What is not built yet?

The [roadmap](/roadmap/) and the runbook list the gaps. There is no resumable chunked restore, which the runbook says is required above about 10 GB, because a logical restore is one transaction. Erasures recorded after a backup are not replayed on restore, so you must re-apply them yourself. A control plane does not switch on scheduled backups for the instances it creates. The customer-facing export tool is not built. None of this was tried against a managed PostgreSQL service. Treat obop as early software and drill before you trust it.

## What to read next

- The [deployment guide](https://github.com/SpaceCorps/obop/blob/main/docs/DEPLOY.md), sections "Backups" and "Upgrades".
- The [recovery runbook](https://github.com/SpaceCorps/obop/blob/main/docs/RUNBOOK-RECOVERY.md) for who does what on a bad day.
- [Security and privacy](/docs/reference/security/) and [Getting started](/docs/getting-started/).
- The post on [how obop protects the books](/blog/books-protected-by-the-database/) and the [source of the backup command](https://github.com/SpaceCorps/obop/blob/main/src/crates/kernel/obop-backup/src/backup.rs).
