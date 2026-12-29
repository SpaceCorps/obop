# Observability

Open **Observability** in the instance that should receive data. No external
monitoring service is required. The module sends nothing until a site or
application is explicitly connected. Installing obop does not report to
SpaceCorps.

![An example dashboard comparing three projects](observability.png)

## First project

1. Give readers `observability.user`. Give the person who connects sources
   both `observability.user` and `observability.manager`. Readers see **all**
   sources, samples and logs on the instance. Dashboard sharing controls the
   saved layout only. Use separate instances for separate trust boundaries.
2. Choose **Connect a source**. Give it a name and, for browser data, an exact
   website origin such as `https://shop.example`. Leave this blank to accept
   only authenticated measurements. Use a separate source for staging.
3. For a website, paste the generated script into each page. For a backend,
   issue a write key, copy it once and store it on that server. Issuing another
   key immediately replaces the old one. Revoke a leaked key or pause a source
   to stop all deliveries. Rotation and revocation write a security event.
4. Send a sample. Choose **Refresh** or turn on **Live**. Look for its name in
   **Add a tile**. Discovery uses the selected period and project.
5. The Portfolio and Website templates are starting points. Edit a template
   to create a personal copy. Use **New dashboard** to duplicate a layout,
   **Edit dashboard** to arrange tiles or open **Name and sharing** to invite
   collaborators by login. Drag tiles or
   use the arrows to reorder. Choose full width in the editor for larger
   charts. The configuration lists also support ordinary record management.

## Websites

Use the public source id, never a bearer key, in markup.

```html
<script defer referrerpolicy="no-referrer"
  src="https://monitor.example/hooks/observe.js" data-source="SOURCE_ID"></script>
```

The script counts one `page_view` per load. Set `data-auto="false"` and
call the event after navigation for client-side routing. After the script loads:

```js
obopObserve.event("signup_completed")
obopObserve.event("trial_started")
obopObserve.increment("games_played", { mode: "multiplayer", map: "mars" })
obopObserve.gauge("players_online", 142)
obopObserve.histogram("response_ms", 85, { region: "north" })
```

The client sets no cookies and sends no credentials, page address, referrer
or visitor identifier. Browser measurements are best effort and can be
forged. The exact origin check helps prevent accidental cross-site reporting.
Filter by channel `server` for trusted counts. Browser logs are refused.
Review your site's notice and data collection choices before enabling it.
Keep personal data, tokens, URLs and request bodies out of logs and tags.

For the obop.dev static site, set `OBOP_SITE_OBSERVATION` to the full HTTPS
source endpoint (for example `https://monitor.example/hooks/observe/SOURCE_ID`)
**when building the site**. This includes a local copy of the script, enables
page counts and changes the English draft privacy notice. Unset it and rebuild
to remove collection. This option only covers static pages. Sign-ups and trial
activity require explicit events from the applications responsible for them.
It never instruments customer instances.

## Servers and CLI

Send one JSON object per request. A successful delivery returns HTTP 204.
The write key only works on that source's collection endpoint. It grants no
access to the instance API. Delivery uses server time. Retrying an accepted
sample counts it again.

```sh
curl -f -H "Authorization: Bearer $WRITE_KEY" -H "Content-Type: application/json" \
  -d '{"kind":"log","name":"orders","level":"warn","message":"Retry scheduled","tags":{"region":"north"}}' \
  "https://monitor.example/hooks/observe/$SOURCE"
```

Kinds are `event` (one occurrence), `counter` (nonnegative increment,
default 1), `gauge` (numeric reading), `histogram` (numeric sample) and
`log` (message up to 2,048 bytes and level trace, debug, info, warn, error or
fatal). Names and tag keys use 1–64 ASCII letters, digits, dot, underscore or
hyphen. Up to 12 string tags of 128 bytes each. Keep cardinality low.

With the operator's usual database and OBOP_TOKEN configured, create a source,
then use the returned id as SOURCE. These commands also work through
`obop remote call` after login with the appropriate groups.

```sh
obop call observation_source create title=Shop origin=https://shop.example
obop call observation rotate source="$SOURCE"
obop call observation ingest source="$SOURCE" 'sample={"kind":"counter","name":"orders","value":4,"tags":{"region":"north"}}'
obop call observation query 'request={"hours":24,"queries":[{"name":"orders","aggregate":"sum","group":"tag:region"}]}'
obop call observation logs 'request={"level":"warn","search":"retry"}'
obop call observation_board list
obop call observation revoke source="$SOURCE"
```

The same commands appear on MCP and authenticated REST at
`POST /api/{model}/{command}`. For example, post the following to
`/api/observation/query` to compare projects and measure a latency percentile.

```json
{
  "request": {
    "hours": 168,
    "queries": [
      {"kind":"event","name":"trial_started","group":"source","channel":"server"},
      {"name":"response_ms","aggregate":"p95","group":"day","filter":{"region":"north"}}
    ]
  }
}
```

Read `value.result` for the signal catalogue, source counts and results in
query order. Supply `source` on a request to restrict the whole report, or on
each query for a mixed board. Instead of hours use inclusive `from_ms` and
`to_ms` Unix timestamps. Groups are minute, hour, day (UTC), source, name,
level, channel or `tag:KEY`. Aggregations are count, sum, avg, min, max,
last, p95 (nearest rank) and distinct (supply `distinct` with a tag key).
For active-account counts, send a project-specific opaque account tag with
a meaningful server event and count its distinct values. Page views alone
cannot measure unique people. Histogram samples retain their actual value.
Funnel tiles rank group totals, without tracking individual journeys.

A missing period has a null value. Previous totals cover the immediately
preceding interval of equal length when available. Time groups only include
buckets with observations. Logs return the newest 200 matches. Live mode
polls logs every five seconds and dashboards every ten seconds.

## Operational limits

The source and dashboard records follow ordinary instance storage rules.
Samples use bounded pages in the shared expiring key-value store with
cross-process compare-and-set. The report window is 90 days. UTC partitions
expire at the end of their last day. Deleting a source stops access to its
history and its old samples expire normally. Treat the measurements and key
hashes as operational data outside the business-record export.

The collection hook accepts 4 KiB per POST, up to 6,000 requests per minute
per instance. Each source allows 600 samples per channel per minute and
16,384 total per UTC day. HTTP 429 indicates a limit. Use upstream batching
into counter increments for frequent actions. Use separate sources if public
traffic must never consume the daily budget of a server integration.

Reports accept up to 32 queries and 128 sources, 512 groups per tile,
2,048 discovered signals, 128 tag names per signal, 250,000 scanned samples
and one million matched tile contributions. Narrow the period or source if a
limit is reached. The module is meant for application telemetry at these
volumes. Alerts, OpenTelemetry and Prometheus adapters are separate work.
