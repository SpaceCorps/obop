---
title: "Purchase orders in obop: from draft to goods received"
description: "Purchase orders in obop: vendors, order lines, send, confirm and receive, stock moves at goods receipt, short deliveries, AI agent approvals and the limits."
date: "2026-12-25"
author: "obop"
---

A purchase order records what you asked a supplier for, at what price, and whether it arrived. The obop Purchase package covers that path from draft to received and hands the goods to Inventory. This post explains vendors, orders, the four actions, receiving, permissions and the limits. The package is version 0.5.0 and marked beta.

## What is in the Purchase package?

The package is a single file, [purchase.toml](https://github.com/SpaceCorps/obop/blob/main/src/packages/purchase.toml). It depends on the base, Products and [Inventory](/blog/inventory-and-stock-moves-in-obop/) packages and adds three models.

A **vendor** holds purchasing terms for a contact: your customer number there, payment terms in days, lead time in days, an [IBAN](https://en.wikipedia.org/wiki/International_Bank_Account_Number) and whether you still buy from them. The contact itself is a normal record from [Contacts](/blog/contacts-and-products-base/). The IBAN is financial personal data, limited to purchase managers, and it is checked for country length and check digits.

A **purchase order** has a number such as PO-00001, a vendor, the vendor's reference, dates, a currency, a receiving location, notes and a total. An **order line** has a product, a description, a quantity, a unit price and an amount.

```bash
obop modules install-from purchase
```

That command installs the package and its dependencies from the catalogue, with the groups `purchase.user` and `purchase.manager`. See the [CLI reference](/docs/reference/cli/) and [apps and modules](/docs/concepts/apps-and-modules/) for how installing works.

## How do the totals and prices work?

The line amount is quantity times unit price, and the order total is the sum of the lines. A new line takes the product's cost as its unit price when you give none, and takes its description from the product. A new order is dated today in the instance currency, which you can change to another [ISO 4217](https://en.wikipedia.org/wiki/ISO_4217) code. Money is stored in minor units, such as cents.

<figure>
<img src="/blog/purchase-orders-in-obop/orders.png" alt="Real screenshot of the purchase order list on a local build with sample data: four numbered orders in sent, draft, confirmed and received states with totals." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of a local instance with an invented vendor and orders.</figcaption>
</figure>

## What are the states of an order?

An order moves through draft, sent, confirmed and received, or is cancelled before it is received. Each step is a named action:

- **send** marks a draft as sent to the vendor.
- **confirm** commits to the order. It needs `purchase.manager` and an approval.
- **receive** records that the goods arrived.
- **cancel** drops a draft or a sent order. Cancelling a confirmed order needs `purchase.manager` and an approval.

Note what send does not do. It marks the state and contacts nobody. You still email or print the order yourself. Confirm does not contact the vendor either. A sent order is a [request for quotation](https://en.wikipedia.org/wiki/Request_for_quotation) in the package's own wording. A confirmed order is what was approved: the order and its lines are no longer changed, except its notes, expected day, receiving location and the units that arrived.

<figure>
<img src="/blog/purchase-orders-in-obop/order.png" alt="Real screenshot of a confirmed purchase order on a local build, with its state steps, total, the Receive goods button, vendor, dates and receiving location." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of a confirmed order waiting for the delivery.</figcaption>
</figure>

For a general introduction, the video [What is a purchase order? The PO process explained](https://www.youtube.com/watch?v=z8BdPHhVnlQ), by Intuit on YouTube, is a short overview. It is about purchase orders in general and not about obop. [Wikipedia](https://en.wikipedia.org/wiki/Purchase_order) covers the legal side of the document.

## What happens when you receive goods?

If the order has a receiving location, receive creates one draft stock move for each line. Units that a receipt with this order's number already books are not booked a second time. Each move is marked as a receipt and carries the order number as its source document. The warehouse then validates the moves, and only then does the stock change. Without a receiving location, the order is marked received and no move is made.

<figure>
<img src="/blog/purchase-orders-in-obop/receipt-move.png" alt="Real screenshot of a draft receipt stock move on a local build, created by receiving a purchase order, with destination Receiving dock and quantity 100." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of a draft receipt made by the receive action.</figcaption>
</figure>

Receiving needs the right to create stock moves, so the user also needs `inventory.user`. Without it, the action is refused and the order stays confirmed. Validating a move needs `inventory.manager`, which can be a different person. That is a simple form of [separation of duties](https://en.wikipedia.org/wiki/Separation_of_duties), though only as good as your group assignments.

If fewer or more units arrive, set the received quantity on the line before you receive. The stock move takes that number. An empty field means the ordered quantity arrived. An order is received once, so a missing remainder needs a new order. A received order shows the value of the goods that arrived beside the ordered total.

## Can an AI agent place orders?

An agent with `purchase.user` can prepare drafts and lines, within its token scopes. Confirming is different. An agent only gets a plan for it, and a person approves before the order becomes confirmed. The same holds for cancelling a confirmed order and for validating stock moves. Sending and receiving are not marked as approval actions, so give an agent only the groups you want it to use.

The reasoning is in [how agents propose and people approve](/blog/how-obop-agents-propose-and-people-approve/) and the [approvals documentation](/docs/agents/approvals/). Masking of personal data, described in [the masking post](/blog/masking-personal-data-from-ai-agents/) and the [docs](/docs/concepts/data-classes-and-masking/), covers the vendor's bank account. An agent can work over [MCP](/docs/agents/mcp/), [REST](/docs/agents/rest/) or the CLI. The [agent safety page](/docs/agents/safety/) is worth reading before you connect one.

## How is this behaviour checked?

The repository has workflow tests that run the whole path: create, send, confirm through an agent plan and a person's approval, receive, validate and check the quantity on the shelf. They are in [model_tests.rs](https://github.com/SpaceCorps/obop/blob/main/src/crates/obop/tests/workflows/model_tests.rs) and [finance_supply_tests.rs](https://github.com/SpaceCorps/obop/blob/main/src/crates/obop/tests/workflows/finance_supply_tests.rs). Automated tests are not the same as use in a real business, so try your own flow first.

## Which lists help you follow up?

The order list has quick filters for three questions a buyer asks. To send shows drafts. To receive shows confirmed orders. Late shows confirmed orders whose expected date has passed. The list also totals the amounts, and a calendar view places orders by their expected date, coloured by state.

The vendor record holds the lead time and payment terms as plain numbers. They are there for you to read. The package does not use the lead time to fill in the expected date, and it does not use the payment terms to schedule a payment. Inactive vendors are no longer offered for new orders, and inactive locations cannot be chosen for receiving, so you can retire a supplier without deleting the history of what you bought.

## What is missing?

- No vendor bills and no [three-way match](https://en.wikipedia.org/wiki/Three-way_match) between order, receipt and bill. The package creates no invoice or bookkeeping entry.
- No tax field on lines, so the total is the sum of the line amounts.
- No emailing or PDF from the send action.
- No partial receipts over several deliveries.
- No automatic orders from low stock.
- No price lists per vendor, and no approval limits by amount.

The [supply chain specification](https://github.com/SpaceCorps/obop/blob/main/docs/spec/supply-chain.md) goes further, and it is a draft design. It places purchasing in a later wave of the plan, so treat the current package as a working start, not the finished [procure-to-pay](https://en.wikipedia.org/wiki/Procure-to-pay) process. See the [roadmap](/roadmap/) for direction.

## How would you start?

Add your contacts, mark the suppliers as vendors and set a cost on your products so that lines fill themselves. Create a warehouse and a receiving location. Then run one small order through every step with two users, one buyer and one stock manager, and compare the result with the delivery note. If you self-host, read [self-hosting obop](/blog/self-hosting-obop-docker-postgresql/) and keep [backups](/blog/backups-restore-and-migrations/) from the first day.

## What to read next

- [Inventory and stock moves](/blog/inventory-and-stock-moves-in-obop/), the next step after a receipt.
- [Sales quotations to orders](/blog/sales-quotations-to-orders/), the selling side.
- [Books protected by the database](/blog/books-protected-by-the-database/).
- [Modules and the free marketplace](/blog/modules-and-marketplace/).
