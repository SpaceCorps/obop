---
title: "Monitoring an obop instance: health, readiness and metrics"
description: "Monitor a self-hosted obop instance with /healthz, /readyz and Prometheus metrics: what each route answers, how to open metrics safely and what to alert on."
screenshot: "/blog/monitoring-an-obop-instance/observability.png"
date: "2026-12-31"
author: "obop"
---

Monitoring a self-hosted obop instance starts with three read-only routes: health, readiness and metrics. They tell you whether the process runs, whether it can use its database and how it is behaving. This post explains each one, how to open metrics safely, what is worth an alert and what you still have to set up yourself.

## What are the three routes?

The [deployment guide](https://github.com/SpaceCorps/obop/blob/main/docs/DEPLOY.md), section "Health and metrics", describes them. They are served next to the API on every instance.

<figure>
<img src="/blog/monitoring-an-obop-instance/routes.png" alt="Diagram, not a screenshot: /healthz asks whether the process serves requests, /readyz whether it can use its database, /metrics gives Prometheus text and is closed by default." width="1200" height="520" style="max-width:100%;height:auto">
<figcaption>Diagram of the three routes and what to do with each.</figcaption>
</figure>

`/healthz` answers 200 with `{"status":"ok"}` while the process serves requests. It asks no database and needs no login. Use it as a liveness check: if it fails, restart the container.

`/readyz` answers 200 with `{"status":"ready"}` when the database answers and its schema is one this build serves. Otherwise it answers [503](https://developer.mozilla.org/en-US/docs/Web/HTTP/Reference/Status/503) with a short reason: database unreachable, database did not answer in time, database is newer than this server, or database needs migration. Use it as a readiness check: take the process out of the load balancer, and do not restart it.

The difference matters. If you restart on a failed readiness check, a slow database turns into a restart loop. The [Kubernetes documentation on probes](https://kubernetes.io/docs/concepts/configuration/liveness-readiness-startup-probes/) describes the same split between liveness and readiness, whatever tool you use.

```bash
curl -i http://127.0.0.1:8080/healthz
curl -i http://127.0.0.1:8080/readyz
```

Both routes are open on purpose and reveal only those words: no versions, host names or driver messages. `/readyz` asks the database at most once every two seconds, however often you call it. With several processes on one database, each answers for itself.

## How do you open the metrics route safely?

`/metrics` returns text in the [Prometheus exposition format](https://prometheus.io/docs/instrumenting/exposition_formats/). It is closed unless you open it.

Set `OBOP_METRICS_TOKEN` to at least 16 characters and have the scraper send it as a bearer token. A shorter value stops the server at start. Without a token, the route exists only when obop listens on a loopback address, and then only for a direct local caller with no proxy headers. On any other address, such as a container listening on `0.0.0.0`, it answers 404.

In a local test on a loopback address, a plain request returned the metrics and the same request with an `X-Forwarded-For` header got 404. If a reverse proxy on the same machine strips forwarding headers, set a token, or the proxy looks like a local caller. The [environment reference](/docs/reference/environment/) lists the variable.

In Prometheus, put the token in the `authorization` block of the [scrape configuration](https://prometheus.io/docs/prometheus/latest/configuration/configuration/), and scrape every 15 to 60 seconds.

<figure>
<img src="/blog/monitoring-an-obop-instance/metrics.png" alt="Real screenshot of the /metrics route of a local obop build in a browser: build info, uptime, request counts, duration histogram, database up and storage faults." width="2160" height="1515" style="max-width:100%;height:auto">
<figcaption>Screenshot of a local instance on SQLite. The numbers come from a short test session.</figcaption>
</figure>

## What do the metrics tell you?

There are no labels per path, user or model, so the metrics do not leak business data through their names. The main groups are these.

- Build and uptime: `obop_build_info` and `obop_process_uptime_seconds`.
- Requests: `obop_http_requests_total` by status class, and a duration [histogram](https://prometheus.io/docs/practices/histograms/).
- Database: `obop_db_up`, `obop_db_ping_seconds` and statement timeouts.
- Connection pools: size, in use, waiting, time to get a connection and refusals.
- Storage faults: requests that met a busy or unavailable database.
- Work and sessions: active sign-in sessions and the connector delivery queue.
- Backups: age, size and duration of the newest verified backup, the last restore drill and whether the last scheduled run failed.

On PostgreSQL there are also figures for WAL archiving and for how far the change history lags. Some series appear only once there is something to report. Backup metrics are absent until the first verified backup. Counters are per process and reset on restart, so sum across processes in the scraper.

## What is worth an alert?

Start with a few alerts that mean someone must act. These are suggestions based on what the series measure, not thresholds the project has tested.

- `obop_db_up` is 0 for a few minutes, or `/readyz` fails.
- `obop_db_pool_acquire_rejected_total` or the timeout counter keeps rising: callers are being turned away.
- `obop_storage_faults_total` with `answer="partial"` rises. The guide says to alert on this one, because part of a change was applied and somebody should read the records it touched.
- `obop_backup_last_run_failed` is 1, or the backup age is older than your schedule allows. Also alert if the backup series are missing altogether.
- The share of 5xx responses rises.

The [alerting overview](https://prometheus.io/docs/alerting/latest/overview/) from Prometheus explains how rules reach a person. Choosing who is woken is your decision; nothing in obop watches by itself. The video [How Prometheus Monitoring works](https://www.youtube.com/watch?v=h4Sl21AKiDg) by TechWorld with Nana is a good introduction to scraping and alerting. It is not about obop.

Backups deserve their own routine beyond a metric. A backup you have never restored is a guess. Read [backups, restore drills and migrations](/blog/backups-restore-and-migrations/) for the drill.

A first scrape setup can be very small. Point a liveness check at `/healthz`, a readiness check at `/readyz` and, if you run Prometheus, one scrape job at `/metrics` with the token. Then write down what each alert means and what the person woken by it should do first. An alert with no next step is soon ignored. For a database alert the first step is usually to look at the database itself and at the address obop was given. For a backup alert it is to run a backup by hand and read the error.

## Is this the same as the Observability module?

No. The routes above watch obop itself. The built-in [Observability module](/docs/observability/) collects events, counters, gauges and logs from your websites and servers and draws them on dashboards. It sends nothing until you connect a source.

<figure>
<img src="/blog/monitoring-an-obop-instance/observability.png" alt="Real screenshot of the Observability app on a local build before any source is connected, with a button to add the first source." width="2160" height="1515" style="max-width:100%;height:auto">
<figcaption>Screenshot of the empty Observability app.</figcaption>
</figure>

It is not a replacement for server monitoring. If the instance is down, a dashboard inside it is down too. Alerts, [OpenTelemetry](https://opentelemetry.io/docs/concepts/signals/) and Prometheus adapters are listed as separate work in its [notes](https://github.com/SpaceCorps/obop/blob/main/docs/OBSERVABILITY.md). Business figures belong in [Dashboards](/blog/dashboards-in-obop/) instead.

## What has not been tried?

The metrics text is written by hand to the format and has not been checked against a real Prometheus. The [self-hosting page](/docs/reference/self-hosting/) says the routes have not been tried against a real load balancer either. So test your own setup: stop the database on a staging copy and watch `/readyz` change and your alert arrive.

Also watch what obop cannot see: disk space, memory, certificate expiry and the database server. The deployment guide says obop does not measure the memory and disk of its server.

Keep the check outside the machine. A monitor on the same host goes quiet when the host does.

## What to read next

- [Self-hosting obop with Docker and PostgreSQL](/blog/self-hosting-obop-docker-postgresql/).
- [Getting started](/docs/getting-started/), if you have no instance yet.
- [File storage options](/blog/obop-file-storage-options/), another choice that affects what you watch.
- [The repository](https://github.com/SpaceCorps/obop), for the code behind the routes.
