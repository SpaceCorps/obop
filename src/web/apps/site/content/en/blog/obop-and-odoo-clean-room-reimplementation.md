---
title: "obop and Odoo: a clean-room re-implementation, and what that means"
description: "obop uses Odoo as its functional reference but copies none of its code. What clean-room means here, what carries over, what does not, and how much is built."
date: "2026-12-20"
author: "obop"
---

obop and Odoo are often put side by side, because obop uses Odoo as its functional reference. This post explains what that sentence means in the project's own rules: what "clean-room" forbids, what obop keeps from Odoo, what it leaves behind, and how much of Odoo's strength is built today. The short answer on the last point is "not much yet", and the documents say so in numbers.

## What does "clean-room" mean for obop?

Clean-room design is an old engineering practice: you copy what a product does, not how it was written. The [Wikipedia article on clean-room design](https://en.wikipedia.org/wiki/Clean-room_design) gives the general idea, and this video tells the best-known story, how Compaq built an IBM PC compatible: [How Compaq Cloned the IBM PC (and Why IBM Couldn't Stop It)](https://www.youtube.com/watch?v=KIzVWwuGy64), by Vintage Technology on YouTube.

For obop the rule is fixed constraint F3 in the [decision register](https://github.com/SpaceCorps/obop/blob/main/docs/DECISIONS.md). In short: Odoo is the functional reference. obop takes no Enterprise code or assets, no copied Community code, views, translations or assets, and no code from the Odoo Community Association (OCA). Behaviour comes from public documentation and from reading Community source to understand it. Charts of accounts and legal rules come from official sources. A running Odoo may be used only as a black-box oracle, to compare outputs. The [glossary](https://github.com/SpaceCorps/obop/blob/main/docs/GLOSSARY.md) repeats the rule in one entry.

The [README](https://github.com/SpaceCorps/obop/blob/main/README.md) says the same thing from the outside: obop is a re-implementation of Odoo's concepts, built in Rust with a Vite+ frontend. It is not a fork and not a port.

<figure>
<img src="/blog/obop-and-odoo-clean-room-reimplementation/diagram-carries-over-and-does-not.png" alt="Diagram, not a screenshot: two boxes. Carries over: concepts, domain syntax, external ids, data through a planned importer. Does not carry: Odoo code, views, translations, assets, OCA code, Python add-ons, XML-RPC clients." width="1200" height="630" style="max-width:100%;height:auto">
<figcaption>A diagram drawn for this post from the decision register and the product document. It is not a screenshot.</figcaption>
</figure>

## Why did the project choose this rule?

Two reasons show up in the documents. The first is the licence. obop is [AGPL-3.0-only](https://www.gnu.org/licenses/agpl-3.0.html) for the whole project, with nothing held back. Odoo Community is LGPL-3 and Odoo Enterprise is proprietary, according to the competitor table in [docs/BUSINESS.md](https://github.com/SpaceCorps/obop/blob/main/docs/BUSINESS.md), which cites the project's own research. Copying code from either into an AGPL-3.0-only tree would be a provenance problem. Writing the behaviour again from documentation avoids it. The [Odoo repository on GitHub](https://github.com/odoo/odoo) and the [Odoo documentation](https://www.odoo.com/documentation/19.0/) are the public sources the rule points to.

The second reason is that much of the work is done by AI agents. The risk register in BUSINESS.md names it directly (BR-20): a model might reproduce Odoo code from memory. The listed mitigations are a provenance policy, an attestation in the pull request template, official sources for charts, and agents never being counted as the author of a sign-off. The [engineering handbook](https://github.com/SpaceCorps/obop/blob/main/docs/ENGINEERING.md) describes the practice: the owner signs off every commit with the [Developer Certificate of Origin](https://developercertificate.org/), agents are recorded with a `Co-Authored-By` trailer, and reviewers flag pull requests that mirror Odoo's structure. The same document says that the review routine itself is still a proposal. A `CONTRIBUTING` file with the attestation is also described there; it does not exist in the repository yet.

## What does obop keep from Odoo?

The decision register lists a small "compatibility surface" (D22). obop uses Odoo's domain syntax as the shape of filters in its API, and `module.name` external ids so that records can be matched on re-import. It plans an importer that reads Odoo export files, or JSON-2 from Odoo 19 and 20, runs first as a dry run inside a transaction, and keeps an identity ledger so that a second run updates instead of duplicating.

The importer is planned, not built. The product document gives the CSV importer for version 0.3 (2027-04-06) and the Odoo importer for 0.6 (2027-09-07), and marks those dates as proposals. Nothing in the repository today reads an Odoo database.

Beyond that surface, "keeps" means ideas: one shared data model, modules that add records and actions, a back office with list, form, kanban and pivot views. The [data model post](/blog/obop-data-model-one-shared-model/) and the [modules and marketplace post](/blog/modules-and-marketplace/) describe how obop builds those ideas.

## What does obop leave behind?

The [product document](https://github.com/SpaceCorps/obop/blob/main/docs/PRODUCT.md), section 7.6, "If you run Odoo today", lists what does not carry over:

- Python add-ons and OCA modules, because third-party code does not run inside the obop process.
- XML views and Studio customisations. There is no converter. The importer moves data, not screens, and custom fields or approval rules are re-created as declarative packages.
- XML-RPC and JSON-RPC clients. A JSON-2 compatible endpoint is deferred until three design partners ask for it or Odoo's own RPC removal creates demand.
- Any Enterprise asset.

What replaces them is obop's own surface: every business action is one typed command, reachable from the [command line](/docs/reference/cli/), the [REST API](/docs/reference/rest-api/) and an MCP server for AI agents. The post [one command, three doors](/blog/one-command-three-doors-cli-rest-mcp/) explains that design.

## How much of Odoo's strength is built today?

The most useful document here is [docs/ODOO-STRENGTHS.md](https://github.com/SpaceCorps/obop/blob/main/docs/ODOO-STRENGTHS.md). It maps 226 strong points of Odoo in 13 areas to obop's code and plans, as of 2026-11-14. It is a draft, every recommendation in it is a proposal, and the owner's rulings win over it. One auditor per area listed the points, and a second reviewer opened the cited files; 48 of the 226 points were corrected by that second pass.

| Status   | Points | Share |
| -------- | ------ | ----- |
| built    | 11     | 4.9%  |
| partial  | 102    | 45.1% |
| planned  | 87     | 38.5% |
| deferred | 25     | 11.1% |
| missing  | 1      | 0.4%  |

So by the project's own count, about one point in twenty was fully built on that date, and nearly half were partial. The document is honest about the gaps. Its accounting section says the ledger is mostly data and that depth such as a tax engine, bills, credit notes and reports is planned for the first wave. Its inventory section says the packages are thin.

You can see the same picture in the public app pages. The [Inventory app](/apps/inventory/) is a beta that moves stock between places, and its page says plainly that nothing checks the source holds enough, so stock can go below zero. The [CRM app](/apps/crm/) is marked stable at version 0.2.3 and keeps leads in four stages. The [Accounting app](/apps/accounting/) is a beta in which tax amounts are typed in by hand.

<figure>
<img src="/blog/obop-and-odoo-clean-room-reimplementation/apps-crm-page.png" alt="Real screenshot of the obop site built locally: the CRM app page, showing maturity Stable, version 0.2.3 and licence Apache-2.0." width="1376" height="880" style="max-width:100%;height:auto">
<figcaption>Screenshot of the CRM app page from a local build of this site.</figcaption>
</figure>

<figure>
<img src="/blog/obop-and-odoo-clean-room-reimplementation/apps-inventory-page.png" alt="Real screenshot of the obop site built locally: the Inventory app page, showing maturity Beta, version 0.6.2 and licence Apache-2.0." width="1376" height="880" style="max-width:100%;height:auto">
<figcaption>Screenshot of the Inventory app page from a local build of this site.</figcaption>
</figure>

## Where does obop plan to differ from Odoo?

The differences the documents name are about how the software is delivered and used, not about a longer feature list.

- **No paid layer.** obop has one edition. The positioning table in BUSINESS.md contrasts it with Odoo's Community and Enterprise split. See [AGPL-3.0-only and no paid tier](/blog/obop-apache-2-licence-and-no-paid-tier/) for the licence details.
- **Agents as first-class callers.** An AI agent works under a person's permissions and proposes changes that a person approves. Read [how agents propose and people approve](/blog/how-obop-agents-propose-and-people-approve/).
- **Self-hosting as one binary and a database.** See [self-hosting obop](/blog/self-hosting-obop-docker-postgresql/).
- **Compliance as part of the product.** The first country is Germany, covered in [the German localisation pack post](/blog/german-localisation-pack-datev-gobd-xrechnung/).

The same BUSINESS.md also lists limits. A suite does not win just by being free, and free software is not free of effort: someone has to run PostgreSQL, apply updates and learn the tool.

## Can I try the Odoo-style filter syntax today?

The command line is the quickest way to see the real system. The [getting started guide](/docs/getting-started/) shows how to install and start obop with sample data. After that, the CLI reference lists every command. This is the shape of a command from the docs:

```bash
obop --help
```

That prints the catalogue the other doors are generated from. For the filter syntax and external ids, read D22 in the decision register before relying on them: the endpoint and the importer are not built yet.

## What to read next

- [docs/ODOO-STRENGTHS.md](https://github.com/SpaceCorps/obop/blob/main/docs/ODOO-STRENGTHS.md): the full 226-point map, with evidence paths.
- [What obop is and is not yet](/blog/what-obop-is-and-is-not-yet/): the same honesty applied to the whole project.
- The [roadmap](/roadmap/) for waves and target dates, all of them proposals unless marked ratified.
- [Contacts and products](/blog/contacts-and-products-base/) and [sales quotations to orders](/blog/sales-quotations-to-orders/) for two apps that exist today.
- The [FAQ](/docs/reference/faq/) for short answers on status and licence.
