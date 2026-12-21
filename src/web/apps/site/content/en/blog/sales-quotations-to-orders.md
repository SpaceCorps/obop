---
title: "obop Sales: quotations, confirmed orders and the draft invoice they create"
description: "How the obop Sales app turns a quotation into a confirmed order and a draft invoice on the same records as CRM and Invoicing, and what it does not do yet."
date: "2026-12-17"
author: "obop"
---

The obop Sales app writes quotations for customers and turns them into confirmed orders. Confirming an order also prepares a draft invoice with the same lines, which the Invoicing app can post. This post follows a quotation from creation to confirmation, shows the rules that guard it, and says what the app does not do yet. It is written from the module's source code, its tests and the repository documents.

## What does the Sales app do?

The [Sales app page](/apps/sales/) describes it as writing quotes for customers and turning them into confirmed orders. The module is built in and written in Rust, in [crates/modules/sales/src/lib.rs](https://github.com/SpaceCorps/obop/blob/main/src/crates/modules/sales/src/lib.rs). It has two models: `sale_order`, which is both a quotation and an order, and `sale_order_line`. It depends on the base, product and CRM modules, so it reuses contacts, products and leads instead of keeping its own copies. The post on [the shared data model](/blog/obop-data-model-one-shared-model/) explains why that works.

<figure style="margin:1.5rem 0">
<img src="/blog/sales-quotations-to-orders/apps-sales-page.png" alt="Screenshot of the Sales app page on the obop website, captured from a local build: the app name, tagline Quotations and orders, its maturity, version and licence." width="1100" height="800" loading="lazy" style="max-width:100%;height:auto">
<figcaption>The Sales app page, captured from a local build of the site. A real page, not a design preview.</figcaption>
</figure>

## What is in an order?

An order has a number, a customer, an optional CRM lead, a state, a total and a currency:

- `number` is a sequence in the form `SO-00042`, assigned when the order is created. Unlike the invoice number, this series is not gapless and never resets, as the [module guide](https://github.com/SpaceCorps/obop/blob/main/docs/MODULES.md) describes for sequences.
- `party_id` is the customer, a reference to a contact. The [Contacts app](/apps/contacts/) holds those records.
- `lead_id` is the CRM lead the quotation was made for.
- `state` is `draft`, `confirmed` or `cancelled`.
- `currency` defaults to the instance's currency.
- `total_minor` is computed as the sum of the lines.

A line has an order, a product, a description, a quantity, a unit price and an amount. The amount is the quantity times the unit price, and all money is a whole number of minor units. The description fills in from the product's name and the unit price from the product's list price, so choosing a product is usually enough. The quantity defaults to 1. A line without a product is allowed, because the product is optional.

## How does a quotation start from a lead?

Creating an order with a `lead_id` takes the customer from the lead. A module test checks it: a lead for "Tools for 25 crews" belongs to the customer "Acme", and a quotation made from the lead gets Acme. If you give a different customer on the quotation, yours wins. This is the link that the [CRM post](/blog/crm-pipeline-leads/) points to. The lead's stage does not change when a quotation is made, and winning a lead does not make a quotation. A person or an agent does each step.

<figure style="margin:1.5rem 0">
<img src="/blog/sales-quotations-to-orders/diagram-lead-to-invoice.png" alt="Diagram, not a screenshot: a CRM lead gives its customer to a quotation, confirming the quotation freezes it as an order, and confirming creates a draft invoice with the same lines." width="1100" height="420" loading="lazy" style="max-width:100%;height:auto">
<figcaption>A diagram of the chain from lead to draft invoice, based on the module source. It is not a screenshot.</figcaption>
</figure>

## What happens when you confirm an order?

The `confirm` action moves an order from `draft` to `confirmed`. Two assertions must hold first, and each has its own message. The order needs a customer: "Choose a customer before confirming the order." And it needs at least one line: "Add at least one line before confirming the order." If either fails, the order stays a draft.

When both hold, the action creates a draft invoice in the same transaction. The invoice copies the order's customer and currency and links back to the order. For each line of the order it creates an invoice line with the same product, description, quantity and unit price. The module's test uses two lines that add up to a total of 120,000 minor units, and checks that the invoice has the same total, one invoice and two invoice lines, and the state `draft`.

The person who confirms also needs the `invoicing.user` group, because the effect creates records in the Invoicing app. A test shows that a user with only `sales.user` is refused, with a message that names `invoicing.user`, and that the order stays a draft. The pattern is the one used by [obop Invoicing](/blog/invoicing-app-gapless-numbers/): the order does not post the invoice. Posting gives the invoice its gapless number and needs its own approval, which the [approvals documentation](/docs/agents/approvals/) explains.

## Why can a confirmed order not be edited?

A confirmed order is frozen. The module declares a guard (decision D77 in [docs/DECISIONS.md](https://github.com/SpaceCorps/obop/blob/main/docs/DECISIONS.md)): while the state is `confirmed`, an update to the order is refused with "A confirmed order cannot be changed. Cancel it to correct it." The lines are frozen with it, and the tests check the error code `immutable_record` with HTTP status 409 for both.

Cancelling is the way out. `cancel` asks "Cancel this order?" and can be taken from any state. A cancelled order can be put back to draft with `reset_to_draft`, which is only allowed from `cancelled`, and then it can be edited and confirmed again. There are two things to know. Cancelling an order does not cancel its draft invoice. And confirming the same order a second time prepares another draft invoice, so the first one has to be dealt with by hand. The app page says both in plain words.

## Can an agent write quotations?

An agent can create and change quotations within its token's limits. None of the Sales actions is marked as needing approval in the module, so `confirm`, `cancel` and `reset_to_draft` run when the caller has the `sales.user` group, and, for `confirm`, `invoicing.user`. Money leaves the picture only at posting, which does wait for a person. An operator who wants more care can narrow an agent's token. [Agent tokens, scopes and revocation](/blog/obop-agent-tokens-scopes-and-revocation/) shows how, and [how agents propose and people approve](/blog/how-obop-agents-propose-and-people-approve/) shows the approval path.

The commands are the same on the command line, in the REST API and over MCP. The [REST API reference](/docs/reference/rest-api/) shows the call shape, `POST /api/{model}/{command}`, and the [OpenAPI specification](https://spec.openapis.org/oas/latest.html) is the standard behind the machine-readable description. For the three doors side by side, read [one command, three doors](/blog/one-command-three-doors-cli-rest-mcp/).

<figure style="margin:1.5rem 0">
<img src="/blog/sales-quotations-to-orders/docs-rest-api-page.png" alt="Screenshot of the REST API reference page of the obop documentation, captured from a local build of the site." width="1100" height="800" loading="lazy" style="max-width:100%;height:auto">
<figcaption>The REST API reference, captured from a local build of the site. A real page, not a design preview.</figcaption>
</figure>

## What is not built yet?

The [sales and CRM specification](https://github.com/SpaceCorps/obop/blob/main/docs/spec/sales-crm.md) describes much more than the module does. It lists a pricing engine, quotation PDFs sent by email, optional lines, validity dates, templates, a customer portal with online acceptance, subscriptions and rental, with many parts marked proposed or for later waves. None of those is in the module today. There are no taxes on order lines, no discounts, no delivery and no stock. Treat the specification as a plan and the module source as the truth. The [roadmap](/roadmap/) lists plans, and it gives no promise of dates for them.

## How can you try it?

Run the demo from the [getting started guide](/docs/getting-started/), open Sales, and create an order for a contact. Add a line with a product. Confirm it, open Invoicing and find the draft invoice with the same lines. Then try to edit the confirmed order and read the message. Use a throwaway database, as the [self-hosting guide](/docs/reference/self-hosting/) advises for anything real.

For background on the whole path, see the video [All you need to know about Quote to Cash (QTC)](https://www.youtube.com/watch?v=QBNOAUYtBHU) from the CommerceCX channel. It is about quote-to-cash in general, not about obop. The [Wikipedia article on sales orders](https://en.wikipedia.org/wiki/Sales_order) gives the basic vocabulary.

## What to read next

Read the [Sales](/apps/sales/), [Invoicing](/apps/invoicing/) and [CRM](/apps/crm/) app pages together, then [workflows and approvals](/docs/concepts/workflows-and-approvals/). The post on [writing a module manifest](/blog/writing-an-obop-module-manifest/) shows how a guard and an effect like these are declared, and the source is on [GitHub](https://github.com/SpaceCorps/obop).
