---
title: "obop Contacts and Products: the base every other app builds on"
description: "How the obop Contacts and Products apps work: one party record, a unique SKU, a cost that needs its own group, and personal data that AI agents see only as tokens."
date: "2026-12-18"
author: "obop"
---

Contacts and Products are the two smallest apps in obop, and the rest of the suite depends on them. Contacts holds the people and companies a business deals with, and Products holds what it sells. This post describes both models, who can read and write each field, how an AI agent sees them, and how a contact is erased. Everything comes from the two modules' source code and the repository documents, and the post says where something is only planned.

## Why start with two small apps?

Sales, Invoicing and Purchase all need to say who a document is for and what is on it. obop does not copy that information into each app. The [Contacts app page](/apps/contacts/) calls it one record for every person and company you deal with, used by Sales, Invoicing, Purchase and other apps. The [Products app page](/apps/products/) describes the list of everything you sell, with name, product code, price and cost.

The two modules are built in and written in Rust. Contacts lives in [crates/modules/base/src/lib.rs](https://github.com/SpaceCorps/obop/blob/main/src/crates/modules/base/src/lib.rs), where its module id is `base`. Products lives in [crates/modules/product/src/lib.rs](https://github.com/SpaceCorps/obop/blob/main/src/crates/modules/product/src/lib.rs) and declares `base` as a dependency. The earlier post on [the shared data model](/blog/obop-data-model-one-shared-model/) explains why one shared record per thing matters, and the [apps and modules concept](/docs/concepts/apps-and-modules/) explains how modules are installed.

<figure style="margin:1.5rem 0">
<img src="/blog/contacts-and-products-base/apps-contacts-page.png" alt="Screenshot of the Contacts app page on the obop website, captured from a local build of the site: the name Contacts, its tagline, maturity, version and licence." width="1100" height="800" loading="lazy" style="max-width:100%;height:auto">
<figcaption>The Contacts app page, captured from a local build of the site. A real page, not a design preview.</figcaption>
</figure>

## What is in a contact?

The model is called `party`, described in the code as a person or organisation the business deals with. It has five fields:

- `name`, the display name. It is the only required field.
- `email`, a work email address, shown as an email link.
- `tax_id`, the tax identifier of a natural person.
- `notes`, free-text internal notes.
- `photo`, a photo or logo as PNG, JPEG, WebP or GIF, up to 2 MiB.

Anyone in the `base.user` group can read and write contacts. The [permission groups concept](/docs/concepts/permission-groups/) explains what a group is. The back office opens the list as a gallery of cards that show the photo, name and email, and the quick-create form asks only for a name and an email. The list is sorted by name.

There is no address, phone number or company hierarchy in this module today. The product description in [docs/PRODUCT.md](https://github.com/SpaceCorps/obop/blob/main/docs/PRODUCT.md) describes the wider suite, and the [roadmap](/roadmap/) is the place to see what is planned. Other modules add their own fields to the shared record through the module system rather than by forking it, as the post on [writing a module manifest](/blog/writing-an-obop-module-manifest/) describes.

## What is in a product?

The model is `product`, a good or service the business sells. Its fields are:

- `name`, required.
- `sku`, the stock keeping unit. The field is marked unique, so no two products share one. The general idea of a [stock keeping unit](https://en.wikipedia.org/wiki/Stock_keeping_unit) is on Wikipedia.
- `list_price_minor`, the list price as a whole number of minor currency units.
- `image`, a picture of the product.
- `cost_minor`, the unit cost, also in minor units.

Storing money as a whole number avoids rounding errors, so 120,000 means 1,200.00 in a currency with two decimals. The demo data has a product called "Consulting day" with the code `SVC-DAY`, a list price of 120,000 and a cost of 70,000. The module has no commands of its own. It uses the generated create, read, update and delete commands that every model gets, which the [REST reference](/docs/reference/rest-api/) lists.

Reading is open to the `product.user` group, and writing needs `product.manager`. A salesperson can see the catalogue but cannot change it.

<figure style="margin:1.5rem 0">
<img src="/blog/contacts-and-products-base/apps-products-page.png" alt="Screenshot of the Products app page on the obop website, captured from a local build of the site: the name Products, the tagline Your products and prices, maturity, version and licence." width="1100" height="800" loading="lazy" style="max-width:100%;height:auto">
<figcaption>The Products app page, captured from a local build of the site. A real page, not a design preview.</figcaption>
</figure>

## Why does cost have its own group?

The `cost_minor` field belongs to a different group, `product.cost_viewer`. Everything else on a product is readable with `product.user`. The module's test shows the effect. A caller with only `product.user` reads the product and the answer lists `product.cost_minor` as denied. A caller who also holds `product.cost_viewer` gets nothing denied.

The practical result matches the app page: a salesperson can quote a price without seeing your margins. The permission is on the field, not on the screen, so it holds for the REST API, the command line and MCP in the same way. The post [one command, three doors](/blog/one-command-three-doors-cli-rest-mcp/) shows those surfaces.

## What does an AI agent see?

Each field carries a data class. In the contacts module, `name` and `email` are marked as a public directory class, `tax_id` as financial and `notes` as internal. The [data classes and masking concept](/docs/concepts/data-classes-and-masking/) explains the classes. The short version is that an agent sees personal data as stable placeholder tokens and sensitive classes not at all.

<figure style="margin:1.5rem 0">
<img src="/blog/contacts-and-products-base/diagram-who-sees-what.png" alt="Diagram, not a screenshot: a table of contact and product fields with what a person sees and what an AI agent sees. Agents see tokens for name, email and notes, and the tax identifier and cost are listed as denied." width="1100" height="490" loading="lazy" style="max-width:100%;height:auto">
<figcaption>A diagram of field visibility, based on the module source and its tests. An agent that holds product.cost_viewer would see the cost. It is not a screenshot.</figcaption>
</figure>

The module's tests check this. A person with `base.user` reads the real name and the real tax number. An agent token reads the same record with masked values, and the REST guide shows an answer like this:

```json
{
  "denied": ["party.tax_id"],
  "value": [{ "email": "EMAIL_1", "id": "01a1...", "name": "NAME_2", "notes": "NOTES_3" }]
}
```

The agent can still work with the record, because the same token stands for the same value. A test also checks that an agent can create a contact with a real value, and that a token written back is restored to the stored original. Narrowing what an agent may do further is the job of [agent tokens and scopes](/blog/obop-agent-tokens-scopes-and-revocation/), and the post on [masking personal data](/blog/masking-personal-data-from-ai-agents/) goes deeper. The [Model Context Protocol](https://modelcontextprotocol.io/) site describes the protocol agents use.

<figure style="margin:1.5rem 0">
<img src="/blog/contacts-and-products-base/docs-data-classes-page.png" alt="Screenshot of the data classes and masking page of the obop documentation, captured from a local build of the site." width="1100" height="800" loading="lazy" style="max-width:100%;height:auto">
<figcaption>The data classes and masking page of the documentation, captured from a local build. A real page, not a design preview.</figcaption>
</figure>

## How is a contact erased?

Privacy law gives people a right to have their data erased in some cases. [Article 17 of the GDPR](https://gdpr-info.eu/art-17-gdpr/) sets that out, and the obop documents do not claim that using the app makes anyone compliant. What the module gives you is a tool.

The `party` model has one command, `erase`. It anonymises the contact in place and records the erasure. It is open only to the `privacy.officer` group, it is marked as dangerous, it asks "Erase this contact's personal data? This cannot be undone." and the done message is "Personal data erased". The command replaces the name, email, tax identifier and notes with the placeholder `[erased]`, and it also clears the photo and deletes the stored file.

An agent cannot run it directly. The command needs approval, so an agent only proposes it and a person approves it, as the [approvals documentation](/docs/agents/approvals/) describes. A test checks that an agent's call returns a plan and leaves the data unchanged, and that a person with the right group can run it directly. After an erase, the contact list hides the placeholder rows by default through a filter, and a person can remove the filter to see them.

The record is anonymised in place rather than deleted, so its id stays. The post on [how agents propose and people approve](/blog/how-obop-agents-propose-and-people-approve/) shows the general flow.

## What builds on these two apps?

The [CRM app](/apps/crm/) refers to a contact through `party_id` on a lead, as the post on the [CRM pipeline](/blog/crm-pipeline-leads/) shows. The [Sales app](/apps/sales/) quotes products to a contact, and the post on [Sales quotations and orders](/blog/sales-quotations-to-orders/) follows it on. The [Invoicing app](/blog/invoicing-app-gapless-numbers/) ends the chain. Products declares `base` as a dependency, and the demo data seeds one contact, "Ada Example", and one product.

## How can you try it?

Follow the [getting started guide](/docs/getting-started/), open Contacts, create a contact and open Products. Then create an agent token and list contacts with it, and compare what you see. For a general introduction to the legal side, see the video [GDPR Article 17 Explained: Right to Erasure (Right to Be Forgotten)](https://www.youtube.com/watch?v=Qr4QYmgmNCQ) from the Privacy Trainer channel. It is about the law in general and not about obop.

## What to read next

Read the [Contacts](/apps/contacts/) and [Products](/apps/products/) pages, then [workflows and approvals](/docs/concepts/workflows-and-approvals/). The source is on [GitHub](https://github.com/SpaceCorps/obop), and the [changelog](/changelog/) lists what changed between versions.
