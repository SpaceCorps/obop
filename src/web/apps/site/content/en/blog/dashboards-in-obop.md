---
title: "Dashboards in obop: tiles, charts and who can see them"
description: "Build business dashboards in obop: KPI, bar, line, pie and table tiles, private or shared boards, what each viewer may see, and the limits of the package."
date: "2026-12-31"
author: "obop"
---

A business dashboard answers a few questions without opening a single list. The obop Dashboards package stores each board and tile as ordinary records, and the back office draws them as numbers, charts and tables. This post shows how to build one, what a tile can calculate, who sees it and where the limits are.

## What is a dashboard in obop?

The package is [dashboards.toml](https://github.com/SpaceCorps/obop/blob/main/src/packages/dashboards.toml), version 0.4.0, marked experimental. It has two models. A dashboard has a title, an owner, a description, a shared flag and a position. A widget, which the screens call a tile, belongs to one dashboard and says what to read and how to add it up.

```bash
obop modules install-from dashboards
```

The package itself computes nothing. It stores definitions. The back office reads each definition, asks the server for the figures and draws them. The [app page](/apps/dashboards/) has the short version, and the [apps and modules guide](/docs/concepts/apps-and-modules/) explains how installable packages work.

This split has a practical effect. Because a tile is a record, you can list it, edit it and create it through the [REST API](/docs/reference/rest-api/) or the [command line](/docs/reference/cli/), like a contact or a lead. There is no separate report file to keep somewhere else.

<figure>
<img src="/blog/dashboards-in-obop/dashboard.png" alt="Real screenshot of a sales dashboard on a local build with sample data: two number tiles, a no access tile, a bar chart, a ring chart, a line chart and a table of leads." width="1200" height="1400" style="max-width:100%;height:auto">
<figcaption>Screenshot of invented leads. The tile named Unknown model points at a model that does not exist, on purpose.</figcaption>
</figure>

## What can a tile show?

A tile has one of five kinds: a single number (KPI), a bar chart, a line chart, a pie chart or a table. It reads one model, such as leads from the [CRM app](/blog/crm-pipeline-leads/). It combines records in one of two ways: it counts them, or it sums a number or money field. There is no average, minimum or maximum.

A chart or table can be split by a field, for example the stage of a lead. If that field is a date, you pick the period: day, week, ISO week, month or year. An empty period means month. The [ISO 8601 week numbering](https://en.wikipedia.org/wiki/ISO_week_date) matters if your business reports by week number, because it can place the first days of January in the previous year.

In the screenshot above, the line chart counts leads by the month they are expected to close. One lead has no close date, so it appears under None. That is useful: a gap in your data stays visible instead of silently dropping out of the total.

A tile can also be filtered. The package describes the filter as field names mapped to exact values, such as only paid orders. In the back office you add conditions in the tile form instead of writing that yourself.

<figure>
<img src="/blog/dashboards-in-obop/add-tile.png" alt="Real screenshot of the Add a tile dialog on a local build: a record type picker, the kind of tile, how to combine records, filter conditions and a title." width="1200" height="750" style="max-width:100%;height:auto">
<figcaption>Screenshot of the tile form: pick the records, the shape and the conditions.</figcaption>
</figure>

## How do you build one?

Open the Dashboards app, choose New dashboard and give it a title. Then add tiles. Edit mode lets you move a tile earlier or later with arrow buttons, change it or remove it.

<figure>
<img src="/blog/dashboards-in-obop/edit-mode.png" alt="Real screenshot of dashboard edit mode on a local build with sample data: buttons to add a tile or a dashboard, and arrows, pencil and bin on each tile." width="1200" height="750" style="max-width:100%;height:auto">
<figcaption>Screenshot of edit mode with invented data.</figcaption>
</figure>

When you have no dashboard yet, the back office can offer to create a starter one from the apps you have installed. The [code that builds it](https://github.com/SpaceCorps/obop/blob/main/src/web/apps/backoffice/src/dashboards/DashboardsApp.tsx) picks a few record counts, up to two money totals and a few charts grouped by status. Treat it as a draft. Delete the tiles that answer no question you have.

A good first board is small. Pick three or four questions you ask every week, and give each one tile. A number tile suits "how much is in the pipeline?". A bar chart suits "where are the leads stuck?". A table suits "which stages have nothing in them?". The video [12 Dashboard design tips for better data visualization](https://www.youtube.com/watch?v=t3cAUt7sOQg) from Geckoboard is a general introduction to these choices. It is not about obop. For the meaning of the term itself, see [performance indicator](https://en.wikipedia.org/wiki/Performance_indicator).

## Who can see a dashboard?

There are two groups. People with `dashboards.user` can read dashboards. People with `dashboards.manager` can create and change them. [Permission groups](/docs/concepts/permission-groups/) explains how groups are given to people.

A dashboard is private to its owner, and to managers, unless it is marked shared. The server enforces this; it is not only hidden in the screen. In a local test, a second user holding only `dashboards.user` listed the dashboards and saw the shared one, not the private one. The same user was refused when trying to create a dashboard. Tiles follow their dashboard. The dialog for a new dashboard in the back office has the shared switch on by default, so turn it off for a personal board.

Sharing a board does not share the data behind it. The back office asks for each figure with the viewer's own sign-in, so a person who may not read the records does not get their totals. A tile they cannot read says "No access". The same message appears for a tile that names a model which does not exist, which is what the screenshot at the top shows. If a tile says this to everyone, check the model name before you change anybody's permissions.

## Can an AI agent build a dashboard?

The records are reachable through the same commands as everything else, on the command line, REST and MCP. An agent with the right scope can read definitions and suggest new tiles. How far it may go depends on its [token scopes](/docs/agents/tokens/) and on obop's [approval rules](/docs/agents/approvals/), which make some actions a proposal that a person decides. Deleting a record is always only proposed by an agent. See [one command, three doors](/blog/one-command-three-doors-cli-rest-mcp/) for how the surfaces relate.

A sensible use is to ask an agent to draft tiles for a new board, then open it yourself and check every figure against the list behind it. Each chart and table tile has an Open list link for that.

## What are the limits?

The package is experimental. It only stores definitions and does not check that a model or field exists when you save one. A tile with a wrong name is accepted and fails when drawn. A sum needs a numeric or money field, and the screen tells you when a tile is not set up correctly.

A tile reads one model. You cannot join two models in one tile, or divide one total by another to get a rate. There is no scheduled report or emailed snapshot in the package. Outbound mail is a separate, early part of obop, covered in [our post on mail](/blog/obop-outbound-mail/).

If you need to measure websites and servers rather than business records, that is the built-in [Observability](/docs/observability/) module, which has dashboards of its own. The [status post](/blog/what-obop-is-and-is-not-yet/) and the [roadmap](/roadmap/) say what else is still early.

## What to read next

- [The CRM pipeline](/blog/crm-pipeline-leads/), the source of the leads used here.
- [The obop data model](/blog/obop-data-model-one-shared-model/), for what a model and a field are.
- [Monitoring an obop instance](/blog/monitoring-an-obop-instance/), for the health of the server itself.
- [The source code](https://github.com/SpaceCorps/obop), if you want to see how tiles are drawn.
