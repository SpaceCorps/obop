---
title: "Observability"
description: "Connect a website or server to obop, track product usage, compare projects on a dashboard and search logs."
lead: "Start with one question. How many people finish a game, how often does an order fail, or how long does a request take?"
---

[Observability](/apps/observability/) is built into obop. You choose which sites and applications send data. Installing obop starts no tracking.

## Connect a project

1. Ask your administrator for `observability.user` to read reports. To manage sources, also request `observability.manager`.
2. Open **Observability** and choose **Connect a source**. Give each project and environment a separate name.
3. For a website, enter its exact origin, such as `https://shop.example`. Include the port if it is nonstandard. Leave the origin blank to accept authenticated measurements only.
4. Copy the generated snippet for a website or issue a write key for a server. Store the key in the server's secret settings. You can only copy it when it is issued.

**Everyone with read access can see all sources, measurements and logs on the instance.** Sharing a dashboard controls who sees the saved layout. Use separate instances when teams need separate access to the data.

## Count website activity

Paste the snippet into each page you want to measure. Replace the example host and source ID with those from your instance.

```html
<script
  defer
  referrerpolicy="no-referrer"
  src="https://monitor.example/hooks/observe.js"
  data-source="SOURCE_ID"
></script>
```

The script counts a `page_view` on each load. It sets no cookies and sends no page address, referrer or visitor identifier. A page view counts a load. One person can generate several. For a single-page app, set `data-auto="false"` and send a page view after each navigation.

Once the script has loaded, call the matching method when the action occurs.

```js
obopObserve.event("signup_completed");
obopObserve.increment("games_played", { mode: "cooperative" });
obopObserve.gauge("players_online", 42);
obopObserve.histogram("response_ms", 85, { region: "north" });
```

Browser data can be forged. Use authenticated server measurements for trusted totals. Never put a server key in a page. Keep personal details, credentials and request bodies out of tags and logs.

## Send server metrics and logs

Set `OBOP_URL`, `SOURCE_ID` and `WRITE_KEY` on the sending server. Each request sends one JSON object. A successful request returns HTTP 204.

```sh
curl -f -H "Authorization: Bearer $WRITE_KEY" -H "Content-Type: application/json" \
  -d '{"kind":"gauge","name":"players_online","value":42,"tags":{"region":"north"}}' \
  "$OBOP_URL/hooks/observe/$SOURCE_ID"
```

To send a log, use the same endpoint with a body like this. Only authenticated callers can submit logs.

```json
{ "kind": "log", "name": "worker", "level": "warn", "message": "Retry scheduled" }
```

## Choose what to display

Open **Dashboards** and select the source and period. Choose **Refresh** or enable **Live**. Start from the Website or Portfolio template, or save your own dashboard. **Add a tile** lists the measurements received in that period.

| Question                            | Measurement              | Calculation                       |
| ----------------------------------- | ------------------------ | --------------------------------- |
| How many sign-ups completed?        | Event `signup_completed` | Count                             |
| How many games were played?         | Counter `games_played`   | Sum, grouped by the `mode` tag    |
| How many players are online?        | Gauge `players_online`   | Last, grouped by the `region` tag |
| How slow were the slowest requests? | Histogram `response_ms`  | 95th percentile                   |

<figure class="shot">
  <img src="/observability/dashboard.png" width="1440" height="1010" loading="lazy" alt="Dashboard comparing page views, sign-ups and orders for three example projects" />
  <figcaption>A saved dashboard with sample data. Each chart uses the projects and period selected above it.</figcaption>
</figure>

Use **Edit dashboard** to move tiles. Under **Logs**, select a source and time range, choose a severity and search for part of a message.

## Query from the command line

After [signing in](/docs/agents/cli/), query the last day of measurements. Replace `SOURCE_ID` with the source record ID.

```sh
obop remote call observation query 'request:={"source":"SOURCE_ID","hours":24,"queries":[{"name":"players_online","aggregate":"last","group":"tag:region"}]}'
```

The same query runs through MCP or an authenticated POST to `/api/observation/query` with a JSON body containing `request`. The source write key cannot read reports.

## When data is missing

Check that the source is active, the browser origin matches exactly and the selected period includes your sample. A rotated key replaces the old one immediately. A source accepts up to 16,384 samples per UTC day. HTTP 429 means a rate or volume limit was reached. Reports cover up to 90 days. The [integration reference](https://github.com/SpaceCorps/obop/blob/main/docs/OBSERVABILITY.md) lists the full limits and query options.
