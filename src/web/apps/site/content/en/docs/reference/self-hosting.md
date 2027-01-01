---
title: "Self-hosting and operations"
description: "Run obop yourself: Docker image, PostgreSQL, the control plane, Sliplane deployment, serving this website, backups, migrations, upgrades, monitoring and the known limits."
lead: "What you need to run obop for real, and an honest list of what you have to do yourself."
---

## The pieces

| Piece         | Command                               | What it does                                                                                                                                                                              |
| ------------- | ------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Instance      | `obop serve`                          | One business: REST, MCP (over HTTP at `/mcp`, or over stdio with `obop mcp`) and the web app. SQLite locally, PostgreSQL when `OBOP_DATABASE_URL` starts with `postgres://`.              |
| Control plane | `obop platform serve`                 | Sign-up, instances, the public website (with `--static`), the forum (`/community`) and the status page (`/status`). One provisioner, chosen with `--provisioner`, creates every instance. |
| Provisioners  | `--provisioner local\|sliplane\|fake` | `local` starts child `obop serve` processes with SQLite; `sliplane` creates a database on a shared PostgreSQL and a Sliplane service per instance; `fake` is for tests.                   |

## One instance with Docker and PostgreSQL

The repository has a root `Dockerfile` and a `docker-compose.yml`. The image contains the `obop` binary, the back office build (`/srv/backoffice`) and the website (`/srv/site`). By default it runs one instance:

```bash
docker compose up --build
```

starts PostgreSQL 18 and obop together, with obop published on `127.0.0.1:8080` (the back office at `/admin/`) and fake demo data in the new database (`--demo`). There is no user until you create one: `docker compose exec obop obop admin create alice --all-groups`, then type a password of 12 or more characters. For production, run the image against your own database:

```bash
docker run -d --name obop -p 8080:8080 \
  -e OBOP_DATABASE_URL=postgres://obop:secret@db.internal:5432/obop \
  ghcr.io/spacecorps/obop:main
docker exec -it obop obop admin create alice --all-groups
```

The published image is built for linux/amd64 only. In production, pin a commit tag (`ghcr.io/spacecorps/obop:<commit>`) instead of the moving `:main`.

Put a reverse proxy with TLS in front. obop speaks plain HTTP.

### Call the API from a browser application on another origin

Set `OBOP_ALLOWED_ORIGINS` to a comma-separated list of exact origins, for example `https://app.example.com`. Only those origins can read answers from `/api` in a browser; the setting is off by default, wildcards are refused when the server starts, and plain `http` is accepted for loopback hosts only (`localhost`, `127.0.0.1`, `[::1]` and names ending in `.localhost`). The API uses bearer tokens, never cookies, so credentialed requests are not allowed. Not yet tried in a real browser or behind a CDN.

### Encrypt the connection to PostgreSQL

A `postgres://` address connects without TLS unless you ask. On any network you do not fully control, add a mode to the address:

```text
postgres://obop:secret@db.example.com:5432/obop?sslmode=require
postgres://obop:secret@db.example.com:5432/obop?sslmode=verify-full&sslrootcert=/etc/obop/db-ca.pem
```

`require` encrypts but does not check who answers. `verify-full` also checks the certificate chain against the root you give (or against the public roots with `sslrootcert=system`) and that the certificate names the host: use it when you can. `verify-ca` checks the chain only. With `require`, `verify-ca` or `verify-full`, a server without TLS makes the connection fail, and so does a certificate that the mode checks and finds wrong; obop does not fall back to a plain connection. `prefer` does fall back and is not recommended. The same parameters work in `--db` for `obop backup`, `restore` and `migrate`. Client certificates are not supported. obop uses rustls, so no system OpenSSL is needed. This has been tried against the stock PostgreSQL 17 image with a self-signed certificate only, not against managed services or connection poolers.

### Connection pool and poolers

Each process uses a pool of 8 PostgreSQL connections by default (`OBOP_DB_POOL_SIZE`), a separate pool of at most 8 for the cross-process locks and a small one for pictures and files, so budget about 20 connections per process against `max_connections`. A long read (a scan, a backup export) holds one connection and nothing else, and blocks no other request. When every connection is busy a call waits two seconds at most and then is refused; a request that meets that before it has changed anything gets `503` with a `Retry-After` header and `{"error":"storage_busy","applied":"none"}` and has changed nothing, so it can be repeated; a request that committed a change and then had a step it needed refused gets `503` with `"applied":"partial"` and must not be repeated blindly; one that lost only an optional step keeps its own answer. After `storage_unavailable` the answer says `"applied":"unknown"`: a change in flight may or may not have been applied. At most 256 calls wait at once. An atomic write takes at most 128 advisory locks however many rows it carries, so many bulk imports at once cannot fill the database's lock table. Every database call has a time limit by kind (5 s for one record, 10 s for a list, 15 s for a scan, 60 s for a batch), and a database that restarts is picked up again without restarting obop. All settings are in [Environment variables](/docs/reference/environment/).

Behind PgBouncer in **transaction mode** set `OBOP_DB_POOLER=transaction` and give `OBOP_LOCK_DATABASE_URL` a direct address of the same database, because the locks need a session that lasts; obop refuses to start with the first and not the second, and when the two addresses reach different databases. A command that names its own address with `--db` (`obop migrate run --db ...`) is a direct connection: it ignores both variables, so give it the direct address. This has been tried against PgBouncer 1.26.1 in transaction mode and the stock PostgreSQL 17 image only; PgBouncer in session mode, other poolers and managed databases have not been tried.

## The control plane and this website

The control plane serves the website with a plain static file server and the sign-up app under `/app/`:

```bash
cd src
(cd web/apps/backoffice && vp build) && deploy/build-site.sh
cargo run -- platform serve --static web/site --instance-static web/apps/backoffice/dist
```

The image does the same with `--static /srv/site`. Run it with `obop platform serve --addr 0.0.0.0:8080 --static /srv/site --provisioner sliplane`.

## Sliplane

The reference layout on Sliplane is one project with three kinds of service: a PostgreSQL 18 service on an internal network (one database and one role per business), the control plane (public, its own SQLite on a volume) and one service per customer instance, started from a published image (`ghcr.io/spacecorps/obop`) or built from the repository. The control plane provisions through the bundled `sliplane` CLI and needs `SLIPLANE_API_KEY` as a secret. All settings are in [Environment variables](/docs/reference/environment/).

## Operating it

### Known limits

- **Build time and memory.** An instance created from a repository builds the Rust workspace on the server. Use the published image (`OBOP_IMAGE`): there is no build.
- **TLS** ends at the platform's proxy and the instance speaks HTTP behind it.
- **Upgrading instances** is one command: `obop platform upgrade-instances --image TAG` moves every running instance to a published image, one at a time, each after a health check, and stops at the first failure. It has run against stand-ins only, not against live Sliplane. A self-hosted instance is upgraded with the new binary: `obop migrate plan`, `obop backup`, `obop migrate rehearse`, then `obop migrate run`.
- **Schema versions.** A database carries its schema version. `obop migrate status|verify|plan|rehearse|run|rollback` shows and applies the steps and keeps a ledger of what ran (a step edited after it ran stops the server); on PostgreSQL `migrate run` needs a verified backup, the stored plan, a rehearsal and your confirmation that the disk has room (`--disk-ok`) (`docs/DEPLOY.md`, "Migration gates"); a server refuses a database newer than itself. A newer package version migrates that package's records only through the `[[migration]]` steps the package declares (`obop modules update ID`; `obop modules plan ID` shows the changes first); a package that declares none gets none, so prefer adding optional fields.
- **Backups.** `obop backup --db URL --out DIR` writes a consistent copy while the server runs, sealed (encrypted and authenticated) when `OBOP_BACKUP_KEY` or `OBOP_SECRET_KEY` is set; `obop backup run` (once, for cron) and `OBOP_BACKUP_SCHEDULE` (a timer in `obop serve`; needs `OBOP_BACKUP_DIR`) take scheduled backups with retention and, with `--copy-to` or `OBOP_BACKUP_COPY_DIR`, a copy to another directory such as a mounted share (an S3-compatible copy is not built); `obop backup verify FILE` checks it; `obop restore --db URL --from FILE` restores it into an empty database; `obop drill` and `deploy/restore-drill.sh` prove a restore end to end; `obop storage check` reports the evidence. The database server itself still needs its own `pg_dump` or WAL archive, and a restore you have not tried is not a backup.
- **Full export.** `obop backup --plain` writes every record and uploaded file as gzip JSON Lines, but not sessions, pending approval plans or rate-limit counters, and stored secrets stay sealed as stored; a sealed backup is the same stream, encrypted. The customer-facing export tool of the product plan is not built.
- **Monitoring.** Every instance serves `GET /healthz` (the process is up), `GET /readyz` (the database answers and its schema fits; 503 with a short reason otherwise) and `GET /metrics` (Prometheus text, including how full the connection pools are and how often callers were refused). The first two are open and reveal nothing else; `/metrics` stays closed until you set `OBOP_METRICS_TOKEN` (or you run bound to loopback). Not yet tried against a real Prometheus or load balancer. The control plane has no such routes yet. Also watch the database.
- **Audit log.** Account, sign-in, security-setting, module and signing events are written to the security log (`security_event`). Change history shows who changed which fields and when. It excludes ordinary reads. You need current read access to the record and each field. Only stored, non-personal choice, yes/no and integer fields with class `none` can show old and new values. For other fields, history keeps only the name. Agents never see values in history. History starts with tracked writes after upgrade. The control plane schedules daily instance backups when the operator sets `OBOP_INSTANCE_BACKUP_DIR` and provides persistent storage. Set `OBOP_INSTANCE_BACKUP_SCHEDULE` to change the interval or `off` to disable the timer.

### Sizing

An instance is one process by default, and several processes may share one PostgreSQL database (sessions, rate limits, approvals and the rest are kept in the database). SQLite is enough to evaluate. Use PostgreSQL for more than one user or for anything you cannot lose. `list` and `search` read the whole model into memory on the server, so very large tables are slow; no index speeds up a filter or a sort yet.

## Security basics

- Run behind TLS. Never expose `--dev-auth`.
- Set `OBOP_SECRET_KEY` (`openssl rand -hex 32`) and keep it, `OBOP_DATABASE_URL`, `SLIPLANE_API_KEY` and agent tokens in a secret store. Without `OBOP_SECRET_KEY` a key is generated and stored in the database next to the data, which protects nothing against someone holding a copy of the database, and backups are not sealed with it.
- Create administrators with a long password (12 or more characters is enforced) and give day-to-day users only the groups they need.

See [Security and privacy](/docs/reference/security/) and [Getting started](/docs/getting-started/).
