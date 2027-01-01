---
title: "Inventory in obop: stock levels and stock moves explained"
description: "How inventory works in obop: warehouses, locations, stock moves, low-stock flags, lots and counts, what an AI agent may do, and what the package does not model."
date: "2026-12-25"
author: "obop"
---

Inventory in obop is built on one rule: a quantity changes only because a stock move says so. You cannot type a new number into a stock record. This post explains the four records of the Inventory package, how a move works, who may confirm it, how counting is done, and what is not modelled. The package is version 0.8.0 and marked beta.

## What does the Inventory package contain?

The whole package is one readable file, [inventory.toml](https://github.com/SpaceCorps/obop/blob/main/src/packages/inventory.toml). It depends on the Products package and defines four models:

- A **warehouse** is a building or site, with a name, a short code and an address.
- A **location** is a place inside a warehouse, such as a shelf. Its kind is internal, receiving, shipping, transit or scrap.
- A **stock item** is the quantity of one product at one location, and optionally one lot.
- A **stock move** is goods going from one place to another, or into or out of the business.

Products come from the base apps described in [Contacts and Products](/blog/contacts-and-products-base/). The product record holds the name and the [SKU](https://en.wikipedia.org/wiki/Stock_keeping_unit), and every other app points at the same record, as explained in [one shared data model](/blog/obop-data-model-one-shared-model/).

<figure>
<img src="/blog/inventory-and-stock-moves-in-obop/stock-levels.png" alt="Real screenshot of the stock list on a local build with sample data: four items with location, quantity on hand, reorder level and a low stock flag." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of a local instance with invented products and quantities.</figcaption>
</figure>

## How do you install it?

Inventory is in the bundled catalogue. From the command line you can install it by its id:

```bash
obop modules install-from inventory
```

Installing brings the Products package with it and adds two permission groups, `inventory.user` and `inventory.manager`. You can also install it from _Customize_ in the back office. The [CLI reference](/docs/reference/cli/) lists the other module commands, [modules and the free marketplace](/blog/modules-and-marketplace/) explains versions, and the [getting started guide](/docs/getting-started/) covers running obop at all.

## How does a stock move change quantities?

A move names a product, a quantity and up to two locations. A receipt has no source location. A delivery or scrap has no destination. An internal transfer has both.

A new move is a draft and changes nothing. When a stock manager validates it, the quantity leaves the source item and arrives at the destination item in one step. An item that does not exist yet is created. Moves are numbered MV-00001 and onward, and each can carry a type and an origin, such as a purchase order number.

<figure>
<img src="/blog/inventory-and-stock-moves-in-obop/stock-moves.png" alt="Real screenshot of the stock moves list on a local build: numbered moves with product, source location, quantity and a draft or done state." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of the moves behind the sample stock levels.</figcaption>
</figure>

A done or cancelled move cannot be changed. If it was wrong, you make a new move that corrects the stock, so the history stays readable. This is the idea behind a [perpetual inventory system](https://en.wikipedia.org/wiki/Perpetual_inventory), and the video [Periodic vs perpetual inventory systems](https://www.youtube.com/watch?v=M9XhzUxTqJ0), by Unleashed Software on YouTube, explains the difference. It is made by another vendor and is not about obop.

## Who can validate a move, and what about AI agents?

A user with `inventory.user` can create a move. Validating it needs `inventory.manager`, and it is an approval action. An agent with both groups and matching token scopes can prepare a move and ask to validate it, but it only gets a plan. Nothing moves until a person approves it, and a test in the repository checks exactly that in the [model tests](https://github.com/SpaceCorps/obop/blob/main/src/crates/obop/tests/workflows/model_tests.rs).

<figure>
<img src="/blog/inventory-and-stock-moves-in-obop/draft-move.png" alt="Real screenshot of a draft delivery move on a local build, open beside the list, with its Validate button, product, source location and quantity." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of a draft move. The stock has not changed yet.</figcaption>
</figure>

For the wider pattern, read [how agents propose and people approve](/blog/how-obop-agents-propose-and-people-approve/) and the [approvals documentation](/docs/agents/approvals/). Which tools an agent sees depends on its groups and scopes, see [agent tokens](/docs/agents/tokens/) and [permission groups](/docs/concepts/permission-groups/). The same commands are reachable over [the CLI, REST and MCP](/blog/one-command-three-doors-cli-rest-mcp/).

## How do low stock and lots work?

Each item can have a reorder level. The item is flagged as low stock when its quantity is at or below that level, or below zero. The list has a filter for it. A reorder level is a warning, not an order: the package does not create purchase orders from a [reorder point](https://en.wikipedia.org/wiki/Reorder_point). For ordering, see [purchase orders in obop](/blog/purchase-orders-in-obop/).

A move can name a lot. Validating it then changes the item of that lot, so one product can sit in several lots at one location. There is one item per product, location and lot, and those three are fixed once the item exists. Stock is never relabelled without a move. Only the reorder level can be edited.

The package has no expiry date or serial number fields. A lot is a text value you type.

## Can stock go below zero?

Yes. Nothing checks that the source location holds enough before a move is validated, so a quantity can become negative. The package allows it on purpose, for virtual places such as suppliers, and counts a negative item as low stock. In practice, check the low stock filter for negative numbers after busy days, since they usually mean a receipt was never validated.

## How do you count stock?

People still do the counting. obop then books the difference. The command `stock_count.apply` takes a stock item and the number you counted, creates an adjustment move for the difference at that moment and validates it at once. It needs `inventory.manager`. An agent may only dry-run it, which shows the difference without booking anything. The code is in [stock_count.rs](https://github.com/SpaceCorps/obop/blob/main/src/crates/modules/obop-finance/src/stock_count.rs).

A count equal to the recorded stock books nothing. Because the difference is worked out when you apply it, a delivery that happened between looking and counting does not leave the figure wrong. Counting a part of the stock on a regular schedule is often called [cycle counting](https://en.wikipedia.org/wiki/Cycle_count). obop does not schedule counts for you.

## How would a first week look?

Create one warehouse with a short code, then a receiving location and a shelf or two. Add a few products with their SKUs. For opening stock, make a move with only a destination for each product and validate it. That gives every item a number that came from a recorded move.

After that, use one kind of move for each event. Goods arriving get a source-free receipt. Goods going to a customer get a move with only a source. Moving from the dock to a shelf is an internal move with both. Damaged goods are scrap. The list has quick filters for moves still to do, receipts, deliveries, stock counts, scrap and late moves, so the person at the warehouse can start the day from the to-do list. At the end of the week, count one shelf and apply the count, then look at which items are flagged low.

## What is not modelled?

The list is long, and it matters before you rely on the package:

- No [inventory valuation](https://en.wikipedia.org/wiki/Inventory_valuation) and no bookkeeping entries from stock moves.
- No reservations: a draft delivery does not hold stock back.
- No units of measure or conversions between them.
- No automatic replenishment.
- No multi-step routes such as pick, pack and ship.

The [supply chain specification](https://github.com/SpaceCorps/obop/blob/main/docs/spec/supply-chain.md) describes much more, including a design where stock is computed from moves in a stronger way. It is a draft specification dated October 2026 and not a description of this package. The [roadmap](/roadmap/) shows direction, and [what obop is and is not yet](/blog/what-obop-is-and-is-not-yet/) gives the wider status.

Try it first with a handful of products. Start stock by validating receipts with no source location, because an item's quantity can no longer be typed in or imported. Keep [backups](/blog/backups-restore-and-migrations/) if you use real data.

## What to read next

- [Purchase orders in obop](/blog/purchase-orders-in-obop/), where receipts come from.
- [Sales quotations to orders](/blog/sales-quotations-to-orders/).
- [The web shop package](/blog/web-shop-and-ecommerce-package/).
- [Apps and modules](/docs/concepts/apps-and-modules/) in the docs.
