---
title: "Self-host a CRM with Docker Compose and PostgreSQL"
description: "Start obop with sample sales data, create your first administrator and check the CRM pipeline. Compare PostgreSQL with a local SQLite trial."
date: "2026-12-14"
author: "obop"
---

Run a local trial of the open-source obop CRM with Docker Compose and PostgreSQL. You can try the sales pipeline with sample data, then [follow a lead through to a draft invoice](/apps/crm/#lead-to-invoice). For a single-user evaluation without Docker, see the SQLite instructions below.

## What you are running

The docs describe three pieces ([Self-hosting and operations](/docs/reference/self-hosting/)). An **instance**, started with `obop serve`, is one business: REST, MCP and the web app in one process. A **control plane**, `obop platform serve`, adds sign-up, many instances and the public website. **Provisioners** decide how instances start. For one business you need only the instance.

The [README](https://github.com/SpaceCorps/obop/blob/main/README.md) sums up the shape as one binary plus PostgreSQL: a Rust backend, a React back office, and no Node on your server. Storage is SQLite locally and PostgreSQL for deployments. The docs recommend SQLite only to evaluate; use PostgreSQL for more than one user or for anything you cannot lose.

## Option one: Docker Compose with PostgreSQL

The repository has a root [Dockerfile](https://github.com/SpaceCorps/obop/blob/main/Dockerfile) and a [docker-compose.yml](https://github.com/SpaceCorps/obop/blob/main/docker-compose.yml) for a local trial. From the [Getting started](/docs/getting-started/) page:

```bash
git clone https://github.com/SpaceCorps/obop.git
cd obop
docker compose up --build -d
```

The Compose file starts PostgreSQL 18 and obop together, published on `127.0.0.1:8080` only, with fake demo data (`--demo`). The first build compiles the Rust workspace and takes a while. The back office is at `http://127.0.0.1:8080/admin/`. There is no user until you create one:

```bash
docker compose exec obop obop admin create alice --all-groups
```

Enter a password of at least 12 characters when prompted. Sign in as `alice` at [the local back office](http://127.0.0.1:8080/admin/), complete two-factor setup if prompted, then open **CRM → Leads → Kanban → Open**. You should see the active pipeline. If the page is still starting, check `docker compose ps` and `docker compose logs obop`.

Use `docker compose down` to stop the demo. The PostgreSQL volume keeps your data. Before using real customer records, read the [operator guide](/docs/reference/self-hosting/) for deployment and backups.

## Option two: a local build with SQLite

This is the route we tried while writing. It needs the Rust toolchain pinned in `src/rust-toolchain.toml`, pnpm and Vite+ (`vp`). On our machine the build took a few minutes.

```bash
cd src
cargo build
vp install
(cd web/apps/backoffice && vp build)
echo "a password of 12+ characters" | cargo run -- admin create alice --all-groups
cargo run -- serve --static web/apps/backoffice/dist
```

We used a database file of our own and another port, signed in as the new administrator and got the back office with sample data. The data lives in `obop.db` in the current directory unless you pass `--db sqlite:///path/to/file.db`. The docs also say `--dev-auth`, which swaps real sign-in for fixed tokens, refuses to bind to anything but localhost, and must never be exposed.

<figure style="margin:1.5rem 0">
<img src="/blog/self-hosting-obop-docker-postgresql/back-office-home-local-build.png" alt="Screenshot of the obop back office from a local SQLite build with sample data: the page Your apps with a Set up your workspace checklist and the first app tiles Contacts, CRM, Products and Sales." width="1920" height="1140" loading="lazy" style="max-width:100%;height:auto">
<figcaption>The back office after the first sign-in on a local build, with sample data. A real screenshot.</figcaption>
</figure>

## Pointing the image at your own PostgreSQL

For production the docs show the image run against your own database, with the address in `OBOP_DATABASE_URL`:

```bash
docker run -d --name obop -p 8080:8080 \
  -e OBOP_DATABASE_URL=postgres://obop:secret@db.internal:5432/obop \
  ghcr.io/spacecorps/obop:main
```

Three notes from the same page. The published image is built for linux/amd64 only. In production pin a commit tag, `ghcr.io/spacecorps/obop:<commit>`, instead of the moving `:main`. And obop speaks plain HTTP, so put a reverse proxy with TLS in front; the image's default command uses `--trust-proxy`, which reads the client address from `X-Forwarded-For`, so run it only behind a proxy you control.

A `postgres://` address connects without TLS unless you ask. Add `?sslmode=require` to encrypt, or `sslmode=verify-full` with `sslrootcert` to also check who answers. The docs say this was tried against the stock PostgreSQL 17 image with a self-signed certificate only, not against managed services or poolers. Behind [PgBouncer](https://www.pgbouncer.org/) in transaction mode you set `OBOP_DB_POOLER=transaction` and a direct `OBOP_LOCK_DATABASE_URL`; that was tried against PgBouncer 1.26.1 only. Every setting is in the [environment variables](/docs/reference/environment/) reference.

<figure style="margin:1.5rem 0">
<img src="/blog/self-hosting-obop-docker-postgresql/docs-self-hosting-page.png" alt="Screenshot of the Self-hosting and operations page of the obop documentation, captured from a local build of the website: the section One instance with Docker and PostgreSQL with the command docker compose up --build." width="1376" height="880" loading="lazy" style="max-width:100%;height:auto">
<figcaption>The self-hosting page in the docs, captured from a local build of this site. A real page.</figcaption>
</figure>

## Settings that matter first

- **`OBOP_SECRET_KEY`.** Generate one with `openssl rand -hex 32` and keep it. Without it a key is generated and stored in the database next to the data, which protects nothing against someone holding a copy of the database, and backups are not sealed.
- **Administrators.** A password of 12 or more characters is enforced. Give everyday users only the groups they need. See [Security and privacy](/docs/reference/security/).
- **`OBOP_ALLOWED_ORIGINS`.** Off by default. Set it only if a browser application on another origin must call the API. Wildcards are refused.
- **`OBOP_METRICS_TOKEN`.** `/metrics` stays closed until you set it, unless you run bound to loopback. `/healthz` and `/readyz` are open and reveal nothing else. We saw `{"status":"ok"}` and `{"status":"ready"}` from a local instance.

## Backups, migrations and updates

The docs list the commands. `obop backup --db URL --out DIR` writes a consistent copy while the server runs, sealed when a key is set. `obop backup verify` checks it and `obop restore` loads it into an empty database. The page says plainly that a restore you have not tried is not a backup, and points to `obop drill` and `deploy/restore-drill.sh` for proving one. Scheduled backups use `OBOP_BACKUP_SCHEDULE` with `OBOP_BACKUP_DIR`. An S3-compatible copy is not built.

A self-hosted instance is upgraded with the new binary: `obop migrate plan`, `obop backup`, `obop migrate rehearse`, then `obop migrate run`. On PostgreSQL `migrate run` needs a verified backup, a stored plan and a rehearsal. The details are in [docs/DEPLOY.md](https://github.com/SpaceCorps/obop/blob/main/docs/DEPLOY.md), and the recovery steps in [docs/RUNBOOK-RECOVERY.md](https://github.com/SpaceCorps/obop/blob/main/docs/RUNBOOK-RECOVERY.md).

## What you still do yourself

The self-hosting page has a "known limits" list, and we repeat its main points:

1. **Database backups.** The database server still needs its own `pg_dump` or WAL archive.
2. **Monitoring.** The health and metrics routes are not yet tried against a real Prometheus or load balancer.
3. **Audit.** The security log records account, sign-in, security and module events. It has no hash chain. Tracked business records now have a separate [change history](/docs/reference/security/) with field access checks.
4. **Size.** `list` and `search` read the whole model into memory, so very large tables are slow, and no index speeds up a filter or a sort yet.
5. **Hosting by SpaceCorps.** A free sandbox with sample data and paid hosting are planned, not open, and no date is promised. See [Pricing](/pricing/) and the [roadmap](/roadmap/).

If you want a short video on running PostgreSQL in a container before you start, Caleb Curry has [Run Postgres in a Docker Container (Easiest PostgreSQL Setup)](https://www.youtube.com/watch?v=Hs9Fh1fr5s8). It is a third-party video about Docker and PostgreSQL in general, not about obop, and we have not checked every step in it.

<figure style="margin:1.5rem 0">
<img src="/blog/self-hosting-obop-docker-postgresql/docs-getting-started-page.png" alt="Screenshot of the Getting started page of the obop documentation, captured from a local build of the website: the heading, the note that SpaceCorps does not host obop for other people yet, and the start of Option 1: self-host with Docker and PostgreSQL." width="1376" height="880" loading="lazy" style="max-width:100%;height:auto">
<figcaption>The Getting started page in the docs. A real page, captured locally.</figcaption>
</figure>

## What to read next

After the first sign-in, [create an agent token](/docs/agents/tokens/) and read how [agents propose and people approve](/blog/how-obop-agents-propose-and-people-approve/). The post [One command, three doors](/blog/one-command-three-doors-cli-rest-mcp/) shows the CLI, REST and MCP against an instance like the one you just started. For the plan, read the [roadmap](/roadmap/) and the [obop repository](https://github.com/SpaceCorps/obop).
