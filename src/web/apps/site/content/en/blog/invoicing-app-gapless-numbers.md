---
title: "obop Invoicing: draft, post and a gapless yearly invoice number"
description: "How the obop Invoicing app works: drafts, posting that assigns INV-2026-00042 style numbers from a gapless yearly series, and why an agent can only propose posting."
date: "2026-12-16"
author: "obop"
---

The obop Invoicing app prepares customer invoices as drafts and posts each one with a number from a gapless yearly series. This post follows an invoice from draft to posted, explains how the number is assigned and why a failed posting does not burn one, and says what the app does not do yet. Everything here comes from the module's source code and the repository's documents; where the design documents describe more than the code, the code is what counts.

## What does the Invoicing app do today?

The [Invoicing app page](/apps/invoicing/) describes it in one line: prepare invoices as drafts, then post each one, which gives it its own number in a yearly series with no gaps. The module is a built-in one, written in Rust in [crates/modules/invoicing/src/lib.rs](https://github.com/SpaceCorps/obop/blob/main/src/crates/modules/invoicing/src/lib.rs), so it is always present and cannot be removed. It has two models, `invoice` and `invoice_line`, and two actions, `post` and `cancel`.

An invoice has a customer (a reference to a contact), an optional source sale order, a currency, a state, a total, a number, an issue date, a due date and two free-text references. The currency defaults to the instance's currency, and an amount is a whole number of minor units, so 120,000 means 1,200.00 in a two-decimal currency, as described by [ISO 4217](https://en.wikipedia.org/wiki/ISO_4217). The total is not typed in: it is computed as the sum of the lines, and each line's amount is its quantity times its unit price. The package text on the site is blunt about the gaps: there are no credit notes, and payments are not tracked.

<figure style="margin:1.5rem 0">
<img src="/blog/invoicing-app-gapless-numbers/apps-invoicing-page.png" alt="Screenshot of the Invoicing app page on the obop website, captured from a local build: the app name, its maturity, version and licence, and the description of drafts and posting." width="1376" height="880" loading="lazy" style="max-width:100%;height:auto">
<figcaption>The Invoicing app page, captured from a local build of the site. A real page, not a design preview.</figcaption>
</figure>

## How does an invoice get created?

You can type a draft by hand, or let the Sales app do it. The [Sales app page](/apps/sales/) says that confirming an order prepares a draft invoice with the same lines, for Invoicing to post, and that the person who confirms also needs access to Invoicing. A confirmed order and its lines are then frozen. If a cancelled order is put back to draft and confirmed again, another draft invoice is prepared, and the first one is not cancelled for you. The [CRM app](/apps/crm/) sits at the start of that chain, with leads that become orders. All three work on the same contact records, which the post on [the shared data model](/blog/obop-data-model-one-shared-model/) explains.

A draft has no number. This matters for the next section: the number is not taken when the invoice is created, so abandoned drafts leave no holes.

## How is the invoice number assigned?

The `number` field is declared as a sequence with the format `INV-{year}-{seq:05}`, gapless, resetting every year, and assigned on the `post` action. In the module source it reads:

```rust
.sequence("INV-{year}-{seq:05}", true, Reset::Year)
.assign_on("post")
```

That gives numbers such as `INV-2026-00001`, then `INV-2026-00002`, and a fresh count in January. The [module guide](https://github.com/SpaceCorps/obop/blob/main/docs/MODULES.md) explains how the counter works. It is kept in a record per model, field and period, and it is read and written in the same transaction as the record. So a posting that fails consumes no number, and two parallel postings cannot share one. `gapless` additionally forbids deleting a record that holds a number. The decision record [D57 in docs/DECISIONS.md](https://github.com/SpaceCorps/obop/blob/main/docs/DECISIONS.md) gives the reasoning.

This is the standard way to get gapless numbers. A plain database sequence is not enough, because the [PostgreSQL documentation for CREATE SEQUENCE](https://www.postgresql.org/docs/current/sql-createsequence.html) states that a value taken by a transaction that later rolls back is not given back. A counter row updated inside the transaction avoids that. The price, which the guide admits, is that numbers are handed out under the write lock, so numbering is serialised.

<figure style="margin:1.5rem 0">
<img src="/blog/invoicing-app-gapless-numbers/diagram-draft-post-number.png" alt="Diagram, not a screenshot: a draft invoice has no number, posting checks the total and the due date and needs a person's approval, and the posted invoice holds a number such as INV-2026-00001 and is frozen." width="1100" height="420" loading="lazy" style="max-width:100%;height:auto">
<figcaption>A diagram of the life of an invoice, based on the module source. It is not a screenshot.</figcaption>
</figure>

## What must be true before an invoice can be posted?

Posting is the `invoice.post` action, which moves `state` from `draft` to `posted`. Two assertions must hold first. The total must not be zero: the message says to add at least one line with an amount, and notes that a credit invoice has a negative total. And if both dates are set, the due date must not be before the issue date. If either check fails the invoice stays a draft and no number is used.

The action needs the `invoicing.manager` group. In the back office the button asks for confirmation: "Post this invoice? It gets its number and can no longer be changed." The `cancel` action is for drafts only, and a cancelled invoice is final too.

## Why can an AI agent only propose posting?

The `post` action is marked as needing approval. A person with the right group posts directly. An AI agent can prepare the draft, with lines, dates and customer, but when it calls `invoice.post` the call becomes a proposal, and a person decides it. The module's own test is named for this: an agent proposes, a human posts. The reason is in the module's header comment: posting is irreversible.

The mechanics are the subject of other posts. [How agents propose and people approve](/blog/how-obop-agents-propose-and-people-approve/) follows a posting request through the Approvals page, [agent tokens and scopes](/blog/obop-agent-tokens-scopes-and-revocation/) shows how to limit what an agent may touch, and [one command, three doors](/blog/one-command-three-doors-cli-rest-mcp/) shows the same `invoice.post` over the CLI, REST and MCP. The [approvals documentation](/docs/agents/approvals/) is the reference. A contact's name and email are masked from agents, so an agent drafting an invoice sees placeholders rather than the customer's details.

## What happens after posting?

A posted invoice and its lines are frozen. The module installs a guard: while the state is `posted` or `cancelled`, an update to the invoice is refused (the back office says "A posted or cancelled invoice cannot be changed."), the lines cannot be changed either, and `delete` fails with the code `immutable_record`. No action leaves `posted`, so there is no way back to draft. The module tests check each of these.

There are limits. Because a posted invoice cannot be reopened and the app has no credit note, a mistake cannot be corrected inside the app today. The finance specification, [docs/spec/finance.md](https://github.com/SpaceCorps/obop/blob/main/docs/spec/finance.md), describes credit notes, payment registration, a ledger and e-invoice output as work to come, and marks much of it Proposed or for a later wave, so do not read that document as a list of built features. The guide also warns that a gapless series can still have a hole if somebody edits the database by hand, and that existing records are numbered only by `obop sequences backfill`.

The site makes no claim about the law, and neither does this post. Whether a numbering scheme satisfies the rules of your country is a question for your accountant. For one country's e-invoicing context, see the post on [e-invoicing for Germany and Sweden](/blog/e-invoicing-for-germany-and-sweden/).

## How can you try it?

The quickest way is the demo described in the [getting started guide](/docs/getting-started/). Open the Invoicing app, add a line to a draft, and press Post as a person with `invoicing.manager`. Then look at the number, and try to edit the invoice. Run it with a throwaway database; the [self-hosting guide](/docs/reference/self-hosting/) covers real deployments.

For a short video on why gaps in invoice numbers matter and how a counter should behave, see [Continuous Number Sequence Performance Improvements in Dynamics 365 - TechTalk](https://www.youtube.com/watch?v=q-oxbuBcElc) from the Microsoft Dynamics 365 Community channel. It is about another product and is not about obop; it is included because it discusses the cost of gapless numbering.

<figure style="margin:1.5rem 0">
<img src="/blog/invoicing-app-gapless-numbers/apps-sales-page.png" alt="Screenshot of the Sales app page on the obop website, captured from a local build: the app name, its version and licence and the text about confirming an order to prepare a draft invoice." width="1376" height="880" loading="lazy" style="max-width:100%;height:auto">
<figcaption>The Sales app page, captured from a local build of the site. It says that confirming an order prepares a draft invoice. A real page, not a design preview.</figcaption>
</figure>

## What to read next

Read the [Sales](/apps/sales/) and [Invoicing](/apps/invoicing/) app pages together, then the [workflows and approvals concept](/docs/concepts/workflows-and-approvals/). If you want to add your own numbered documents, the post on [writing a module manifest](/blog/writing-an-obop-module-manifest/) shows the `sequence` field. Plans for the books are on the [roadmap](/roadmap/), and the source is on [GitHub](https://github.com/SpaceCorps/obop).
