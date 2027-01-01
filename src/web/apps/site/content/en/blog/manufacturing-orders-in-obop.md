---
title: "Manufacturing orders in obop: bills of materials to stock"
description: "Manufacturing orders in obop: bills of materials, order states, copying components, shortage warnings, stock moves on finish and what MRP features are missing."
date: "2026-12-27"
author: "obop"
---

A manufacturing order says what you will make, how many, and which parts it takes. The obop Manufacturing package links a bill of materials to orders and, when production is finished, to stock moves. This post walks through the recipe, the order states, the component lines and the limits.

## What is a bill of materials in obop?

A [bill of materials](https://en.wikipedia.org/wiki/Bill_of_materials) is the recipe for one product. In the package it has a finished product, a name, the quantity one run makes, optional assembly notes and an active flag. Each component line names a [product](/blog/contacts-and-products-base/) and how many units one run uses. The video [What is a Bill of Materials (BOM)? Why is it Important?](https://www.youtube.com/watch?v=2762vGCckHs) by Eye on Tech on YouTube explains the general idea and is not about obop.

The package is [manufacturing.toml](https://github.com/SpaceCorps/obop/blob/main/src/packages/manufacturing.toml), version 0.4.0, marked experimental. It depends on Products and [Inventory](/blog/inventory-and-stock-moves-in-obop/).

```bash
obop modules install-from manufacturing
```

That installs the package and its dependencies, with the groups `manufacturing.user` and `manufacturing.manager`. Only managers can change recipes. See [apps and modules](/docs/concepts/apps-and-modules/).

<figure>
<img src="/blog/manufacturing-orders-in-obop/bom.png" alt="Real screenshot of a bill of materials on a local build with sample data: product, name, quantity per run, assembly instructions and an active switch." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of an invented bill of materials for a gift box.</figcaption>
</figure>

## How do you create a manufacturing order?

You choose an active bill of materials, a quantity and a production location. The order gets a number such as MO-00001, takes its product from the recipe and starts today. You can add a deadline and the name of the person responsible.

The component lines are not created with the order. On the screen, an order without lines shows one button, "Add components from the bill of materials". It copies the recipe's lines, scaled to the order quantity and rounded up. Pressing it again adds nothing. Through the API or CLI you create the lines yourself, for example with `manufacturing_order_line.bulk_create`, the same call the button makes.

<figure>
<img src="/blog/manufacturing-orders-in-obop/new-order.png" alt="Real screenshot of a draft manufacturing order on a local build, with a message that there are no components and a button to add them from the bill of materials." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of a new order before its components are added.</figcaption>
</figure>

If you change the quantity after adding lines, the screen says where the lines differ from the recipe and offers its figures. The code is in [Components.tsx](https://github.com/SpaceCorps/obop/blob/main/src/web/apps/backoffice/src/apps/manufacturing/Components.tsx).

## Which states does an order pass through?

An order is draft, confirmed, in progress, done or cancelled:

- **confirm** needs `manufacturing.manager`, a finished product, a production location and at least one component.
- **start** moves a confirmed order into progress.
- **finish** closes it and creates the stock moves. It checks the same three things again.
- **cancel** works only on a draft. A confirmed order cannot be cancelled.

A done or cancelled order, and its component lines, can no longer be changed. That last rule keeps the record of what was used stable, a basic form of [audit trail](https://en.wikipedia.org/wiki/Audit_trail). Plan your confirmations with the cancel rule in mind.

## What happens to stock when you finish?

Finishing creates one draft move for each component, out of the production location, and one move for the finished product into it. Every move is of kind production and carries the order number as its source. The warehouse then validates them, and only then do quantities change. Finishing therefore needs `inventory.user`, and validating needs `inventory.manager`.

The screen compares the components with the stock at the production location and marks what is short. This is a warning, not a block. Stock can go negative when a move is validated, as the workflow test in [finance_supply_tests.rs](https://github.com/SpaceCorps/obop/blob/main/src/crates/obop/tests/workflows/finance_supply_tests.rs) shows on purpose: it finishes an order with a part that was never received and checks the negative balance.

<figure>
<img src="/blog/manufacturing-orders-in-obop/short.png" alt="Real screenshot of a manufacturing order in progress on a local build, warning that three of three components are short at the production location, with needed and available units." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of the shortage warning on an order in progress.</figcaption>
</figure>

To get parts in, buy them with [purchase orders](/blog/purchase-orders-in-obop/), whose receipts book into a location.

## Which lists help you plan?

The order list shows number, recipe, quantity, location, dates and state. Quick filters show orders in progress and late ones, meaning past the deadline and neither done nor cancelled. A calendar places orders from planned date to deadline, coloured by state. A pivot report sets products against states with the quantity as the measure. The deadline field warns three days ahead.

## Can an AI agent manage production?

An agent works through the same commands, within its token scopes, over [MCP](/docs/agents/mcp/), [REST](/docs/reference/rest-api/) or the CLI. The package marks none of its own actions as needing approval, so an agent holding the manager group could confirm an order by itself. Give agents the user group only, unless you mean more. Validating stock moves in Inventory is an approval action, so stock does not change from an agent's order without a person. See [agent safety](/docs/agents/safety/), [token scopes](/blog/obop-agent-tokens-scopes-and-revocation/) and [approvals](/docs/agents/approvals/).

## What does a worked example look like?

The screenshots use an invented gift box. The recipe says one run makes one set from one gift box, one tea towel and one ceramic mug. An order for 20 sets therefore needs 20 of each part, and the copy button fills in exactly those lines.

The quantity per run matters when a recipe makes more than one unit. If a run makes 10 units and uses 3 of a part, an order for 25 units needs 7.5, and the copied line is rounded up to 8. Check rounded lines, because the stock move takes the number on the line, not the exact fraction.

In the example, the shop floor held none of the three parts, so the order in progress shows all of them as short. The fix is to receive the parts first and validate that receipt. Finishing anyway would be allowed, and validating the moves would then leave negative stock that someone has to explain later.

## Who does what?

A small workshop can split the work by group. A production lead holds `manufacturing.manager` to write recipes and confirm orders. The people at the bench hold `manufacturing.user` to create, start and finish orders. A stock keeper holds `inventory.manager` and validates the moves after counting. With that split, the person who says the work is done is not the person who books the stock. The [permission groups page](/docs/concepts/permission-groups/) explains how groups work.

## What is missing?

This is a simple recipe and order package, not a full [manufacturing resource planning](https://en.wikipedia.org/wiki/Manufacturing_resource_planning) system:

- No work centers, routings or work orders, and no time logging.
- No multi-level planning: a sub-assembly needs its own order, which you create.
- No [material requirements planning](https://en.wikipedia.org/wiki/Material_requirements_planning) run or automatic orders.
- No production cost or accounting entry.
- No lots, serial numbers or [traceability](https://en.wikipedia.org/wiki/Traceability) beyond the order number on each move.
- No partial completion, by-products or scrap.

The [supply chain specification](https://github.com/SpaceCorps/obop/blob/main/docs/spec/supply-chain.md) designs most of these under manufacturing, placed in a later wave and waiting for a design partner. Treat that as a plan. See the [roadmap](/roadmap/).

## How would you start?

Create your products, a warehouse and a production location. Write one recipe for something you assemble often. Receive the parts, make a small order, copy the components, confirm, start and finish it. Then validate the moves and count the shelf. If the count and the system agree, add more recipes. Back up your data early, as described in [backups and restore](/blog/backups-restore-and-migrations/).

## What to read next

- [Inventory and stock moves](/blog/inventory-and-stock-moves-in-obop/).
- [Purchase orders](/blog/purchase-orders-in-obop/).
- [Modules and the free marketplace](/blog/modules-and-marketplace/).
- [What obop is and is not yet](/blog/what-obop-is-and-is-not-yet/).
