---
title: "What obop is, and what it is not yet: a status report from the repository"
description: "A plain status report on obop, the open-source business platform: what runs today, what is partly built, what is only a plan, and how to try it yourself."
date: "2026-12-19"
author: "obop"
---

obop is an open-source business platform in early code: a Rust server with one command catalogue for the CLI, REST and MCP, a generated back office, a few built-in apps and a set of bundled packages. This post is a status report. It says what runs today, what is partly built, what exists only as a specification, and how to try it, using the README, the roadmap page and the product documents of the repository. Where the documents differ in age, the post says so.

## What is obop?

The [README](https://github.com/SpaceCorps/obop/blob/main/README.md) calls it an operating system for businesses: accounting, invoicing, sales, CRM, stock and, later, more areas, as modules on one shared data model. Odoo is named as the functional reference, and the project describes itself as a clean-room re-implementation of concepts, not a copy of anyone's code. The [about page](/about/) lists the principles: one data model, agents as first-class but limited users, open and portable, and honest about what is finished.

Three commitments define the product. It is free software under [AGPL-3.0-only](https://www.gnu.org/licenses/agpl-3.0.html) with no paid tier in the software. Every capability is a typed command reachable from the CLI, the REST API and [MCP](https://modelcontextprotocol.io/), so the web interface is one client among several. And it is one Rust binary plus PostgreSQL, with SQLite for local use. The post on [one command and three doors](/blog/one-command-three-doors-cli-rest-mcp/) shows the second point in practice.

<figure style="margin:1.5rem 0">
<img src="/blog/what-obop-is-and-is-not-yet/apps-list-page.png" alt="Screenshot of the list of apps on the obop website, captured from a local build of the site." width="1376" height="880" loading="lazy" style="max-width:100%;height:auto">
<figcaption>The list of apps, captured from a local build of the site. A real page, not a design preview.</figcaption>
</figure>

## What runs today?

The [roadmap page](/roadmap/) has a "Built today" list. In short:

- **The kernel.** One command dispatcher behind REST, MCP over stdio and over HTTP at `/mcp`, and the CLI, with permission groups, field-level access, data classes, masking for agents, approvals and governed state fields.
- **Storage.** SQLite and PostgreSQL.
- **Operations.** Backups with an optional seal, restore, restore drills, scheduled backups with retention, and a migration ledger. The post on [backups, restore drills and migration gates](/blog/backups-restore-and-migrations/) explains them.
- **Apps.** Six built-in apps with a page: Contacts, Products, CRM, Sales, Invoicing and Connectors. On top of those, 24 declarative packages are bundled in the marketplace and can be installed and removed at runtime. See [apps and modules](/docs/concepts/apps-and-modules/) and the post on [the marketplace](/blog/modules-and-marketplace/).
- **People and security.** Argon2id passwords, sessions, scoped agent tokens, and two-factor sign-in with an authenticator app or a passkey.
- **The web app.** Screens generated from the registry: launcher, list, board, record panel, themes, and a module builder. It is available in seven languages, with six machine-drafted translations.
- **A control plane.** `obop platform serve`, where people can sign up and create instances.

The agent side is the part most people ask about. An agent gets a scoped token, sees personal data as placeholders, and can only propose the steps a module marks as needing approval, which a person then decides. Read [how agents propose and people approve](/blog/how-obop-agents-propose-and-people-approve/), [agent tokens, scopes and revocation](/blog/obop-agent-tokens-scopes-and-revocation/) and [masking personal data](/blog/masking-personal-data-from-ai-agents/).

<figure style="margin:1.5rem 0">
<img src="/blog/what-obop-is-and-is-not-yet/roadmap-page.png" alt="Screenshot of the roadmap page of the obop website, captured from a local build of the site: the heading and the start of the Built today list." width="1376" height="880" loading="lazy" style="max-width:100%;height:auto">
<figcaption>The roadmap page, captured from a local build of the site. A real page, not a design preview.</figcaption>
</figure>

## What is only partly built?

The roadmap has a separate list for things that exist in a simplified form. Bundled apps compute only some of their figures: totals of their own lines, numbers from a series and stock quantities are computed, while other amounts, such as tax in Accounting, are still typed in. Knowledge visibility is a label, not an enforced rule. And MCP sign-in through the browser has been tried only against the project's own test client and automated tests, not against Claude Desktop, claude.ai or Claude Code.

A recent example of the gap between documents is the Accounting app. The roadmap page says a posted entry can still be edited, but the package at version 0.7.0 declares a guard that freezes posted entries, and decision D77 records that the guard is built in the command layer. The page is older than the package. The post on [how obop protects the books](/blog/books-protected-by-the-database/) goes through it.

## What is not built yet?

The roadmap lists these as not built, and the post repeats them without softening:

- **Code tiers for modules.** Packages cannot run code of their own yet. They use a small expression language for computed fields, checks and conditions. See the [module manifest reference](/docs/reference/module-manifest/).
- **Agent token management.** Today an agent token never expires; it stops working when its owner is disabled.
- **A change history for business records.** At publication, only the security log covered account and module events. Tracked records now have [change history](/docs/reference/security/) with old and new values for eligible fields.
- **Typed columns.** Records are JSON documents, so the schema manager that would issue typed DDL is not built.
- **Country packs and e-invoicing formats.** The only bundled country package is the experimental Accounting Sweden. Germany is the first country the owner has decided. A reader for e-invoices exists as a library, covered in [the e-invoice reader post](/blog/e-invoice-reader-obop-edi/), and the post on [e-invoicing for Germany and Sweden](/blog/e-invoicing-for-germany-and-sweden/) gives the context.
- **Importers** for other systems. Only a generic CSV import and a SIE file import exist.
- **A hosted service.** SpaceCorps does not host obop for other people yet. Nothing is charged. The one planned paid service is dedicated hosting.

## What is the plan, and how firm is it?

The product plan has five waves. Wave 0, from October to December 2026, is foundations. Wave 1 is planned for January to September 2027 and aims at the smallest working loop: kernel, invoicing, accounting with tax, German e-invoicing, CRM, sales and basic stock, plus the CSV and Odoo importers and a public alpha and beta. Version 1.0 is a target for 2028. The roadmap says plainly that dates in the plan are targets or proposals, not promises, and that the owner ruled to keep the dates and cut scope. The full text is in [docs/ROADMAP.md](https://github.com/SpaceCorps/obop/blob/main/docs/ROADMAP.md), and the open questions are in [docs/DECISIONS.md](https://github.com/SpaceCorps/obop/blob/main/docs/DECISIONS.md).

A small team at SpaceCorps and [community contributors](https://github.com/SpaceCorps/obop/graphs/contributors) build obop with help from AI agents. The project is self-funded. The roadmap treats delivery dates as a risk. Compare the features available today with the ones you need, and look for benchmarks before relying on performance claims.

<figure style="margin:1.5rem 0">
<img src="/blog/what-obop-is-and-is-not-yet/diagram-built-partly-planned.png" alt="Diagram, not a screenshot: three columns. Built: one command catalogue, storage, backups, six built-in apps, 24 packages, agent tokens. Partly built: accounting guard in the command layer, some totals typed in, MCP sign-in tried on a test client. Not built: country packs, change history, typed columns, a hosted service, version 1.0." width="1100" height="420" loading="lazy" style="max-width:100%;height:auto">
<figcaption>The roadmap at publication. Change history has since shipped for tracked records.</figcaption>
</figure>

## How can you try it today?

You run it yourself. The [getting started guide](/docs/getting-started/) offers two routes. With Docker and PostgreSQL:

```bash
git clone https://github.com/SpaceCorps/obop.git
cd obop
docker compose up --build
docker compose exec obop obop admin create alice --all-groups
```

The first build compiles the Rust workspace and takes a while. The Compose file starts obop with demo data on localhost only. Then open the back office, install an app and, if you like, connect an agent over MCP with the guide to [connecting over MCP](/docs/agents/mcp/). To see what the protocol is, the [Model Context Protocol talk on Anthropic's channel](https://www.youtube.com/watch?v=CQywdSdi5iA) is a short introduction by the people who created it. If something is wrong, the [issue tracker](https://github.com/SpaceCorps/obop/issues) is the place to say so.

## What to read next

- The [roadmap](/roadmap/), which this post summarises, and the [list of apps](/apps/) with their maturity labels.
- The [documentation index](/docs/) and the [REST API post](/blog/obop-rest-api-and-openapi/).
- The posts on [the data model](/blog/obop-data-model-one-shared-model/) and [self-hosting with Docker and PostgreSQL](/blog/self-hosting-obop-docker-postgresql/).
- The [repository](https://github.com/SpaceCorps/obop) itself, including [CLAUDE.md](https://github.com/SpaceCorps/obop/blob/main/CLAUDE.md), the working rules of the project.
