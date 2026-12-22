---
title: "Apache-2.0 and no paid tier: obop's licence and its one planned service"
description: "obop is Apache-2.0 with no paid edition. What the licence decisions say, what contributors sign, and the one planned paid service: hosting, not yet offered."
date: "2026-12-20"
author: "obop"
---

obop is licensed under Apache-2.0 for the whole project, and it has no paid edition. This post explains what that means in practice, which decisions in the repository set it, what contributors agree to, and the one thing SpaceCorps plans to charge for: hosting, which is not offered or charged yet. If you are choosing business software, the licence is part of the risk you take, so it helps to read what is actually written down.

## What does Apache-2.0 allow?

The full text is in the [LICENSE file](https://github.com/SpaceCorps/obop/blob/main/LICENSE) at the root of the repository and on the [Apache Software Foundation site](https://www.apache.org/licenses/LICENSE-2.0). It is an [OSI-approved licence](https://opensource.org/license/apache-2-0) with the SPDX identifier [Apache-2.0](https://spdx.org/licenses/Apache-2.0.html). The [Apache licence FAQ](https://www.apache.org/foundation/license-faq.html) and [choosealicense.com](https://choosealicense.com/licenses/apache-2.0/) summarise it in plain words. In short, you may use, change, share and host the software, including for a business, as long as you keep the licence and notices. It includes an express patent grant from contributors. It gives no trademark rights and no warranty.

The [NOTICE file](https://github.com/SpaceCorps/obop/blob/main/NOTICE) names the copyright holder as "SpaceCorps contributors". If you want a spoken overview of how Apache sits among the common licences, this video is a fair start: [Every Open Source License Explained in 11 Minutes (MIT, GPL, Apache, AGPL)](https://www.youtube.com/watch?v=SX1VtT2rKs8), by Dots and Arrows on YouTube.

## What did the owner decide?

The positioning and governance document, [docs/BUSINESS.md](https://github.com/SpaceCorps/obop/blob/main/docs/BUSINESS.md), opens with a box that says licence and price are settled. On 2026-10-01 the owner ruled that the whole project is Apache-2.0 and completely free. The rulings are numbered in the [decision register](https://github.com/SpaceCorps/obop/blob/main/docs/DECISIONS.md): OR-1 chooses the licence and OR-2 removes any proprietary layer. The document lists what does not exist, and the list is concrete:

- no AGPL, no "application exception", no contributor licence agreement;
- no `ee` directory of paid code, no open-core split;
- no paid feature list, plans, tiers or per-seat prices for the software;
- no marketplace commission and no paid partner programme.

The same document states that obop has one codebase, one edition and one licence, and that security fixes, data export, the API, the CLI, MCP, multi-company, ledger integrity and the audit log are never gated, "because nothing is". Capabilities that earlier drafts had put on a paid list, such as SAML for several identity providers or SIEM streaming, are ordinary backlog items now: neither withheld nor promised.

<figure>
<img src="/blog/obop-apache-2-licence-and-no-paid-tier/diagram-free-and-planned.png" alt="Diagram, not a screenshot: a green box listing what is free under Apache-2.0 and a yellow box listing what is planned but not offered, namely dedicated hosting and proposed hosted plans with an AI allowance." width="1200" height="630" style="max-width:100%;height:auto">
<figcaption>A diagram drawn for this post from BUSINESS.md, the hosting price file and the hosted AI spec. It is not a screenshot.</figcaption>
</figure>

## What do contributors sign?

There is no CLA and no copyright assignment. Every commit carries a Developer Certificate of Origin sign-off (`Signed-off-by`), described at [developercertificate.org](https://developercertificate.org/). Contributors keep their copyright and license their work under Apache-2.0, "inbound equals outbound". The decision register (D82) draws one consequence: changing the licence of the whole project would need every contributor's consent.

Two details are worth stating carefully. First, the required CI check that rejects commits without a sign-off is not built yet; the document says it will be built when outside contributors appear. Second, the team is largely AI agents. The owner signs off every commit, agent-authored ones included, and agents are recorded with a `Co-Authored-By` trailer. The [engineering handbook](https://github.com/SpaceCorps/obop/blob/main/docs/ENGINEERING.md) says that counsel is still asked to confirm that this satisfies the certificate. See also [obop and Odoo: a clean-room re-implementation](/blog/obop-and-odoo-clean-room-reimplementation/) for the provenance rule that goes with it.

The dependency policy is part of the licence story too. Permissive and MPL-2.0 dependencies are allowed. GPL, AGPL, SSPL, BUSL, ELv2 and other non-OSI licences are excluded from anything shipped, with a few borderline cases sent to counsel.

## What is the one planned paid service?

SpaceCorps plans one paid thing: hosting. On 2026-10-27 the owner ruled (OR-22) that it would be a service on dedicated servers from [Sliplane](https://sliplane.io), priced at three times the provider's list price for the same size on that date, rounded up to the next price ending in 9. Nothing is offered or charged yet. The [pricing page](/pricing/) says so in a badge, and the numbers live in one file, [web/apps/site/data/hosting.ts](https://github.com/SpaceCorps/obop/blob/main/src/web/apps/site/data/hosting.ts), which the site build checks against the "never below three times" rule.

The planned servers, in euro per month excluding VAT, are 1 vCPU and 1 GB RAM for 29, 2 and 2 for 59, 3 and 4 for 89, 4 and 8 for 139, 8 and 16 for 269, and 16 and 32 for 679. Each has 20 GB of NVMe storage, and extra storage is 15 per 50 GB. The server is not shared with other customers, and the page adds that it runs "the same free software: leave any time and self-host".

<figure>
<img src="/blog/obop-apache-2-licence-and-no-paid-tier/pricing-page.png" alt="Real screenshot of the obop pricing page from a local build: Self-hosted at 0 euro, and planned dedicated servers from 29 euro a month, with a badge saying planned, not yet offered or charged." width="1200" height="900" style="max-width:100%;height:auto">
<figcaption>Screenshot of the top of the pricing page from a local build of this site. The D110 plans are further down the page.</figcaption>
</figure>

## What about hosted plans with an AI allowance?

A newer proposal goes further than OR-22. Decision D110, written on 2026-12-19, proposes hosted plans with a monthly AI allowance. It is marked PROPOSED and it is not ratified. OR-2 and OR-22 say that the only paid thing is dedicated hosting, and D110 would add a paid plan with an AI allowance for the hosted service only. Until the owner rules, OR-2 and OR-22 stand as written. The software would stay Apache-2.0 and every plan would have every module. The post [Hosted obop with an AI allowance](/blog/hosted-obop-with-an-ai-allowance-planned/) describes the code and says that none of it has run against a real payment account or a real model. The pricing page shows these plans too, in a block of their own with its own heading and badge (in English "Proposal only. Not decided, not offered, not charged", translated into the site's other six languages; the words of the plans are in English only). They are a proposal, and the owner has ruled only on the dedicated-server prices above. The in-product agent is described in [the AI agent inside obop](/blog/the-ai-agent-inside-obop/).

There is also a planned free sandbox with sample data only, targeted at the public beta. It is not a hosting offer: it would hold no real data and carry no service level.

## How does this compare with other projects?

BUSINESS.md has a competitor table, and the figures in it come from the project's research, dated around 2026-10-01. It says Odoo Community is LGPL-3 with a proprietary Enterprise edition, that ERPNext is GPL-3.0 with no paid feature tier and earns money from hosting, and that Twenty uses AGPL-3.0 with enterprise-licensed files. It also notes that Cal.com closed its source on 2026-04-14. The point the document draws is narrow: Apache-2.0 for every released version, with no CLA, makes a closed relicence hard. It does not claim that free software is free of effort. Someone still has to run PostgreSQL or SQLite, apply updates and keep backups; the posts on [self-hosting](/blog/self-hosting-obop-docker-postgresql/) and [backups and restore](/blog/backups-restore-and-migrations/) cover that work.

The trademark is the one lever the licence does not give away. Apache-2.0 grants no trademark rights, SpaceCorps holds the mark, and a written trademark policy is still a proposal.

<figure>
<img src="/blog/obop-apache-2-licence-and-no-paid-tier/faq-page.png" alt="Real screenshot of the obop FAQ page from a local build, showing the questions on cost and licence and their short answers." width="1200" height="900" style="max-width:100%;height:auto">
<figcaption>Screenshot of the FAQ page from a local build of this site.</figcaption>
</figure>

## How do I check this myself?

Read the files, not this post. This command prints the licence header of the repository's licence file from a clone:

```bash
head -n 5 LICENSE && cat NOTICE
```

Then read the box at the top of BUSINESS.md and OR-1, OR-2 and OR-22 in the decision register. If a document and this post ever disagree, the document wins, and the [FAQ](/docs/reference/faq/) gives the short version of the same answers.

## What to read next

- [What obop is and is not yet](/blog/what-obop-is-and-is-not-yet/): which parts are built, partly built or planned.
- [obop and Odoo: a clean-room re-implementation](/blog/obop-and-odoo-clean-room-reimplementation/): how the clean-room rule protects the licence.
- [Modules and the marketplace](/blog/modules-and-marketplace/): the free plugin registry and what a module author chooses.
- The [roadmap](/roadmap/) and the [self-hosting reference](/docs/reference/self-hosting/).
