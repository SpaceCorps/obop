---
title: "obop CRM: a lead pipeline from new to won or lost, for people and agents"
description: "How the obop CRM app tracks sales leads: four stages, a kanban board, a required lost reason, and why an AI agent can move a lead without waiting for approval."
date: "2026-12-17"
author: "obop"
---

The obop CRM app keeps track of possible sales as leads that move through four stages, from new to won or lost. This post describes the lead record, the stage rules the module enforces, the kanban board, and what an AI agent may do with a lead. Everything comes from the module's source code and the repository documents. The design specification describes a much larger CRM; this post separates what is built from what is only planned.

## What does the CRM app do today?

The [CRM app page](/apps/crm/) puts it in one sentence: keep track of possible sales, from the first contact until you win or lose them. The module is built in and written in Rust, in [crates/modules/crm/src/lib.rs](https://github.com/SpaceCorps/obop/blob/main/src/crates/modules/crm/src/lib.rs). It has a single model, `lead`, and it depends on the base module for contacts. That is the whole of the app today: a lead list, a board and four actions.

<figure style="margin:1.5rem 0">
<img src="/blog/crm-pipeline-leads/apps-crm-page.png" alt="Screenshot of the CRM app page on the obop website, captured from a local build: the name CRM, the tagline Follow your sales leads, its maturity, version and licence, and the description of leads." width="1100" height="800" loading="lazy" style="max-width:100%;height:auto">
<figcaption>The CRM app page, captured from a local build of the site. A real page, not a design preview.</figcaption>
</figure>

## What is in a lead?

A lead is a prospective deal with a contact. Its fields are:

- `title`, a short description of the opportunity. It is the only required field.
- `party_id`, a reference to a contact record. This is the customer that a quotation made from the lead is for.
- `contact_name` and `contact_email`, the person you are talking to.
- `expected_revenue_minor`, the expected revenue as a whole number of minor units, so 500,000 means 5,000.00 in a currency with two decimals ([ISO 4217](https://en.wikipedia.org/wiki/ISO_4217) lists those currencies).
- `expected_close`, a date.
- `lost_reason`, free text.
- `stage`, one of `new`, `qualified`, `won` or `lost`.

The contact name and email are marked as personal data. The post on [masking personal data from AI agents](/blog/masking-personal-data-from-ai-agents/) explains what that means for an agent that reads a lead. Everyone with the `crm.user` group can read and write leads. Groups are explained in the [permission groups concept](/docs/concepts/permission-groups/). The shared contact record behind `party_id` is the one described in the post on [the shared data model](/blog/obop-data-model-one-shared-model/).

## How does a lead move through the stages?

The stage is governed. A new lead must start as `new`: creating one as `qualified`, `won` or `lost` is refused with a message that the stage starts as "new". After that it moves only along the declared transitions.

<figure style="margin:1.5rem 0">
<img src="/blog/crm-pipeline-leads/diagram-lead-stages.png" alt="Diagram, not a screenshot: a lead starts as new, can be qualified from new, and can be marked won or lost; marking it lost needs a lost reason." width="1100" height="420" loading="lazy" style="max-width:100%;height:auto">
<figcaption>A diagram of the four stages, based on the module source and its tests. It is not a screenshot.</figcaption>
</figure>

There are four actions:

- `qualify` moves a lead from `new` to `qualified`. It is the one action that has a required starting stage.
- `mark_won` moves a lead to `won` from any stage.
- `mark_lost` moves a lead to `lost`. It asks for confirmation ("Mark this lead as lost?") and needs the `lost_reason` field to be filled in.
- `reopen` moves a lead back to `new`.

The module's tests check this. A lead can go `new`, `qualified`, `won` and `new` again. Moving to `lost` without a reason fails with a message that the lead needs `lost_reason`, and it works once the reason is saved. Qualifying twice fails, because `qualify` is only allowed from `new`. The decision behind this is recorded as D48 in [docs/DECISIONS.md](https://github.com/SpaceCorps/obop/blob/main/docs/DECISIONS.md).

The result is a small state machine rather than a free text field. A report that groups leads by stage can then trust the values, and nobody can write "Qualifed" by mistake.

## What does the board show?

The default view of the lead list is a kanban board, a board of cards in columns as described in the [Wikipedia article on kanban boards](https://en.wikipedia.org/wiki/Kanban_board). Each card shows the title, the contact name, the expected revenue and the expected close date, and the module asks for the revenue to be summed for each column. The list view shows title, customer, contact, revenue, close date and stage. A quick-create form needs only the title, the contact name and the revenue. There is also a report that puts stages in rows and measures the expected revenue.

Dragging a card to another column is the same as updating the stage. The module's tests say so: a kanban move and the explicit action agree, and both obey the same rules. A card cannot jump into `qualified` from `won`; it has to be reopened first.

Lost leads show an extra section, "Why it was lost", with the reason. The board is generated from the module description, which the post on [writing a module manifest](/blog/writing-an-obop-module-manifest/) explains.

## Can an AI agent work the pipeline?

Yes, and none of the four actions needs approval. The module declares no approval requirement, which is different from posting an invoice. That follows the repository's approach: an agent proposes the actions that are hard to undo, and the rest it can do under its token's limits. A lead's stage can be changed back with `reopen`, so an agent that qualifies a lead by mistake costs little.

The same commands work in three places: the command line, the REST API and MCP. The post [one command, three doors](/blog/one-command-three-doors-cli-rest-mcp/) shows the pattern, and the [REST reference](/docs/reference/rest-api/) lists the call shape. An agent token can be narrowed to the `crm.user` group only, as [agent tokens, scopes and revocation](/blog/obop-agent-tokens-scopes-and-revocation/) explains. The [approvals documentation](/docs/agents/approvals/) lists which actions wait for a person, and the [Model Context Protocol](https://modelcontextprotocol.io/) site describes the protocol agents use to call them.

<figure style="margin:1.5rem 0">
<img src="/blog/crm-pipeline-leads/docs-approvals-page.png" alt="Screenshot of the approvals page of the obop documentation, captured from a local build of the site." width="1100" height="800" loading="lazy" style="max-width:100%;height:auto">
<figcaption>The approvals page of the documentation, captured from a local build of the site. A real page, not a design preview.</figcaption>
</figure>

## What comes after a won lead?

A lead is the start of the chain. The [Sales app](/apps/sales/) can create a quotation from a lead with `lead_id`, and the quotation takes the lead's customer unless you give another one. The module's test for this uses a lead for "Tools for 25 crews" and checks that the new quotation has the same customer. The post on [Sales quotations and orders](/blog/sales-quotations-to-orders/) follows the chain on, and the post on the [Invoicing app](/blog/invoicing-app-gapless-numbers/) ends it.

Note that winning a lead does not create an order in the current code. The two apps are linked by the `lead_id` field on the quotation, and a person or an agent makes the quotation.

## What is planned but not built?

The [sales and CRM specification](https://github.com/SpaceCorps/obop/blob/main/docs/spec/sales-crm.md) describes a bigger CRM: sales teams, configurable stages per team, probability and forecasts, lead scoring, tags, an email alias for capture, and marking a lead won when an order is confirmed. It marks parts as later waves and parts as proposed, and the current module has none of those. The spec is a plan, not a feature list. The [roadmap](/roadmap/) is the place for dates, and it makes no promises beyond what it says.

## How can you try it?

Start the demo from the [getting started guide](/docs/getting-started/) and open CRM. Create a lead, drag it to Qualified, then try to move it to Lost without a reason and read the message. For a video on the idea of pipeline stages, see [What is a Sales Pipeline? Definition and the Key Sales Pipeline Stages](https://www.youtube.com/watch?v=_C_H7-s7dAA) from the Pipedrive channel. It is about another vendor's product and about sales pipelines in general. It is not about obop.

## What to read next

Read the [CRM](/apps/crm/) and [Contacts](/apps/contacts/) app pages, then [workflows and approvals](/docs/concepts/workflows-and-approvals/). The general background on [customer relationship management](https://en.wikipedia.org/wiki/Customer_relationship_management) is on Wikipedia, and the source is on [GitHub](https://github.com/SpaceCorps/obop).
