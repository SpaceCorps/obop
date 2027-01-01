---
title: "Company equipment register in obop: who holds which laptop, and its state"
description: "The experimental obop Equipment package: who holds each device and who had it before, receipts with prices, software seats, approvals and what is still missing."
date: "2026-12-26"
author: "obop"
---

A company equipment register answers three questions: what devices do we own, who has each one, and what state is it in. The obop Equipment package does this for laptops, monitors and other devices, and also keeps what they cost and who has a seat in your software. This post explains the model, the actions, the permissions and the limits. The package is version 0.1.2, marked experimental, and new enough that it is not in the bundled catalogue yet.

## What is in the Equipment package?

The whole package is one file, [equipment.toml](https://github.com/SpaceCorps/obop/blob/main/src/packages/equipment.toml). An equipment category is a kind of thing, such as Laptop or Monitor, and is either a device category or a subscription category. An equipment item is one device the company owns, with a category, a serial number, an optional old sticker label, notes and a holder. Around these sit the handovers, the receipts with a price log, and the software tools with their seats.

It depends on the [Human Resources package](https://github.com/SpaceCorps/obop/blob/main/src/packages/hr.toml), because a holder is an employee record, and vendors come from your [contacts](/blog/contacts-and-products-base/). Installing Equipment brings HR along, and HR stays while Equipment is installed. To see how one file becomes a working app, read [writing an obop module manifest](/blog/writing-an-obop-module-manifest/) or the [module manifest reference](/docs/reference/module-manifest/).

<figure>
<img src="/blog/obop-equipment-register/items-list.png" alt="Real screenshot of the obop back office on a local build: five made-up devices with category, holder and state, and a menu with purchases, software tools and reports." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of a local instance with invented devices and people.</figcaption>
</figure>

## How do you install it?

Because it is not in the catalogue yet, install it from the file in a checkout of the [repository](https://github.com/SpaceCorps/obop):

```bash
obop modules install src/packages/equipment.toml
```

The command installs the HR dependency first and then adds three permission groups: `equipment.user`, `equipment.manager` and `equipment.approver`. Back up before adding packages to a live instance; [our backups post](/blog/backups-restore-and-migrations/) shows how. If you have not run obop yet, start with [self-hosting](/blog/self-hosting-obop-docker-postgresql/) or the [getting started guide](/docs/getting-started/). `obop modules plan src/packages/equipment.toml` shows first what an install would do, and the [CLI reference](/docs/reference/cli/) lists the other module commands.

## What states can a device be in?

An item is `in_stock`, `assigned`, `in_repair`, `retired` or `lost`. It starts in stock, and each change goes through a named action. You cannot edit the state or the holder field directly.

- **assign** hands an item in stock to an employee, and asks who.
- **take_back** returns it to stock and clears the holder. **take_back_damaged** does the same for a worn or damaged item, and asks what is wrong.
- **send_to_repair** and **pick_up_for_repair** send it to repair, from stock or from an employee. From an employee, that person stays the holder.
- **return_to_holder** and **back_to_stock** end the repair. The item can also go to a new holder.
- **retire** takes an item in stock out of use for good.
- **report_lost** marks a held item lost, and **found** puts it back in stock.

Each action has a source state, so an item cannot jump from stock to lost, and a held item must be taken back before it is retired.

<figure>
<img src="/blog/obop-equipment-register/item-assigned.png" alt="Real screenshot of an assigned item panel on a local build, showing its state steps and the Take back, Take back damaged and Pick up for repair buttons." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of one assigned item. The actions shown depend on its state.</figcaption>
</figure>

## Who had this laptop before?

Every handover is kept: who got the item, on which day and at which hour, when it came back and in what condition. The item shows its own history, and the Assignments report shows all of them. The person and the dates cannot be rewritten. If a repaired item goes to somebody else, the old handover ends and a new one starts.

## How do receipts and prices work?

A manager enters a receipt with the vendor, the day and one line per device, and can attach a photo or PDF. **Record** adds one item to stock for each line, with its price before VAT, and locks the lines. If a price was wrong, **Correct price** changes it and asks for a reason. A log that cannot be edited keeps the old price, the new price, the reason, the person and the time.

## What do unused software seats cost?

A software tool has a total price, billed monthly or yearly, and a number of seats. A manager gives each person a seat and ends it when they no longer need it. obop then shows the cost per month, the price of one seat and what the empty seats cost. It only keeps the record: ending a seat does not remove the person from the tool itself.

<figure>
<img src="/blog/obop-equipment-register/software-tool.png" alt="Real screenshot of a software tool on a local build: ten seats for 1,000 SEK a month, eight in use, 200 SEK of unused cost and a warning that the seats exceed the total." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Ten seats paid for and eight used. The warning shows because one person's seat has a higher price of its own.</figcaption>
</figure>

## Who can do what, and what about agents?

A user with `equipment.user` reads items, categories and handovers and runs the everyday actions. Adding and editing items and categories needs the manager group, and only managers see receipts, prices and costs. Retiring an item or reporting it lost needs the approver group, and both are approval actions. The groups do not include each other, so managers and approvers need `equipment.user` as well. To pick an employee in the back office, a user also needs `hr.user`.

For AI agents this matters. An agent with the right groups can hand an item to an employee directly, but it can only propose retiring it, reporting it lost or handing back a repaired one, and a person then decides. That is the same pattern we described in [how agents propose and people approve](/blog/how-obop-agents-propose-and-people-approve/) and in the [approvals documentation](/docs/agents/approvals/). Token scopes narrow what an agent can touch, as covered in [agent tokens and revocation](/blog/obop-agent-tokens-scopes-and-revocation/).

The holder field is marked as personal data, so an agent reads a masked token and not the name. [Masking personal data from AI agents](/blog/masking-personal-data-from-ai-agents/) explains how that works, and [data classes](/docs/concepts/data-classes-and-masking/) gives the rules. Under the [GDPR](https://gdpr-info.eu/), a record of which employee holds which device is still data about that employee, so say in your own privacy notice that you keep it.

## Why do categories have an asset threshold?

Small purchases are often booked as a cost at once, and larger ones as a fixed asset. A device category must carry an asset threshold: a net price up to which a device is a cost, and above which it is a fixed asset. Only a manager sees the threshold, it has a currency, and it cannot be negative. A subscription category has none, because a subscription is never a fixed asset.

The package stores the number. It does not compare it with a purchase price or create bookkeeping entries. A category can also carry a yearly loss in percent, and its new items then show what they lose in their first year. For the accounting side, the general idea is described by the [IAS 16 standard on property, plant and equipment](https://www.ifrs.org/issued-standards/list-of-standards/ias-16-property-plant-and-equipment/), but the right threshold depends on your country and your accountant.

<figure>
<img src="/blog/obop-equipment-register/categories.png" alt="Real screenshot of the categories list on a local build: a subscription category and two device categories, with useful life in months for laptops." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of the categories. Design tools is a subscription category.</figcaption>
</figure>

## What happens when an employee leaves?

Offboarding an employee keeps them as the holder, so the item does not silently return to stock. A user takes it back when it is collected. If it is in repair, it goes to stock or to another employee, not back to someone who has left. An offboarded employee cannot be given a new item, and an employee who holds or has held an item cannot be deleted. These cases are covered by the package's [item tests](https://github.com/SpaceCorps/obop/blob/main/src/crates/obop/src/equipment_items_tests.rs) and [category tests](https://github.com/SpaceCorps/obop/blob/main/src/crates/obop/src/equipment_tests.rs).

Items are numbered EQ-00001 and onward by obop, and the number cannot be typed or changed. The old label field lets you search for the sticker already on a device while you move over. A category with items cannot be deleted, but it can be marked inactive, which keeps its history.

## How would you move an existing list over?

Start with the categories, then the items. The list views have an import button and a CSV export, and the package tests check that an import is held to the same category rules as a single edit. For each device, put the sticker you already use in the old label field and the maker's serial number in the serial field, which must be unique. obop gives each item its own EQ number, so you do not need to invent one.

Import creates records, not history. After the import, items are in stock without a price. Hand each one out with the assign action so that the holder is set by a real step, and set a price with **Correct price** where you need one. Do a trial run on a test instance with a few rows before you load the whole list.

## What is missing?

This is a first version. It shows the loss of the first year, but not what a device is worth on a given day. A handover cannot have a past date. There is no warranty, no reminder and no screen for an employee to see their own devices. The maintenance design in [the supply chain specification](https://github.com/SpaceCorps/obop/blob/main/docs/spec/supply-chain.md) covers repair teams and schedules, and it is a plan, not part of this package. Try it with sample data first, and keep your current list until you trust it.

If you are new to asset tracking, [IT Asset Management (ITAM) Explained in Under 5 Minutes](https://www.youtube.com/watch?v=Mvduh-wvcGs), by AssetLoom on YouTube, gives a short overview of the lifecycle idea. It comes from another product's maker and is not about obop. A general description of the field is also on [Wikipedia](https://en.wikipedia.org/wiki/IT_asset_management).

## What to read next

- [obop Contacts and Products](/blog/contacts-and-products-base/), the base the other apps build on.
- [The obop data model](/blog/obop-data-model-one-shared-model/), for how packages link records.
- [Modules and the free marketplace](/blog/modules-and-marketplace/).
- [Apps and modules](/docs/concepts/apps-and-modules/) in the docs, and the [roadmap](/roadmap/).
