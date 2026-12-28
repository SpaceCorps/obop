---
title: "Point of sale in obop: till sessions, sales and refunds"
description: "Point of sale in obop: the register screen, till sessions and cash counts, payments, stock moves, refunds with approval and why it is not a fiscal till yet."
date: "2026-12-27"
author: "obop"
---

A point of sale records what was sold at the counter, how it was paid and whether the cash drawer matches. The obop Point of Sale package does this with tills, sessions, sales and payments, plus a register screen. This post explains the flow, the checks the server makes, and the important limit: it is not a certified fiscal till.

## What does the package contain?

The package is [pos.toml](https://github.com/SpaceCorps/obop/blob/main/src/packages/pos.toml), version 0.8.0, marked experimental. It depends on the base, [Products](/blog/contacts-and-products-base/) and [Inventory](/blog/inventory-and-stock-moves-in-obop/) packages. It adds these records:

- **Till**: the name of the shop or counter, receipt header, usual opening cash, included tax rate and stock location.
- **Session**: one shift, from opening the drawer to closing it.
- **Sale** and **sale lines**: what was sold, with quantity, price, discount and tax rate.
- **Payments**: cash, card, bank transfer, voucher or other.

```bash
obop modules install-from pos
```

Installing it also installs Inventory and adds the groups `pos.user` and `pos.manager`. See the [CLI reference](/docs/reference/cli/).

## How does the register screen work?

The register is a touch-first screen for a [point of sale](https://en.wikipedia.org/wiki/Point_of_sale). You open or resume a session, tap products in a grid or scan a [barcode](https://en.wikipedia.org/wiki/Barcode), change quantities, give a discount on a line and press Pay. It takes cash, card or both, shows the change and lets you print a receipt.

<figure>
<img src="/blog/point-of-sale-in-obop/register.png" alt="Real screenshot of the obop register on a local build with sample products: a product grid, three lines in the cart, a total of 34.50 euro and a Pay button, with a Not for fiscal use badge." width="1200" height="750" style="max-width:100%;height:auto">
<figcaption>Screenshot of the register with invented products.</figcaption>
</figure>

Card payments are only recorded. The package does not talk to a card terminal. You take the payment on the terminal and may store its reference. Card numbers must never be stored in obop, only the provider's reference; the [PCI Security Standards Council](https://www.pcisecuritystandards.org/) sets the rules for card data.

The screen uses the same commands as everything else, so the [REST API](/docs/agents/rest/), the CLI and [MCP](/docs/agents/mcp/) can do each step. The code is in [PosTerminal.tsx](https://github.com/SpaceCorps/obop/blob/main/src/web/apps/backoffice/src/apps/pos/PosTerminal.tsx). For background on such systems in general, see [What is a POS System and How Does It Work?](https://www.youtube.com/watch?v=IUyS9Lpiy3o) by Square Australia on YouTube, which is not about obop.

## What does the server check on each sale?

Line totals and the sale total are computed from the lines. Tax included in the prices is computed per line from the till's rate, given in [basis points](https://en.wikipedia.org/wiki/Basis_point), so 2500 means 25 percent. See [value-added tax](https://en.wikipedia.org/wiki/Value-added_tax) for the general idea.

A sale cannot be marked paid until the payments cover the total. A line needs at least one unit, no price below zero and at most 100 percent off. Receipt numbers such as R-2026-000042 are a gapless series that starts again each year. A paid, refunded or cancelled sale, its lines and its payments are frozen. A cancelled sale keeps its number.

<figure>
<img src="/blog/point-of-sale-in-obop/sales.png" alt="Real screenshot of the sales list on a local build with three numbered receipts, two paid and one refunded, with totals." width="1200" height="750" style="max-width:100%;height:auto">
<figcaption>Screenshot of the sales list with gapless receipt numbers.</figcaption>
</figure>

## How are the cash drawer and sessions handled?

A till has one open session at a time. A new session proposes the cash counted when the till last closed, and otherwise the usual opening cash. The expected cash is the opening cash plus the cash payments of paid sales. After you count the drawer, the difference is computed.

Closing a session needs a `pos.manager` and an approval. It is refused while a sale is still a draft. If the counted cash differs from the expected cash, a note must explain why. A closed session keeps the expected cash it closed with, and only its note can change.

Two settings on the till, cash control and allow refunds, are recorded only. Nothing checks them, so do not rely on them as controls.

## What happens to stock and refunds?

If the till has a stock location, paying a sale creates a draft stock move for each line, named after the receipt. The warehouse validates the move, and only then does stock change. The person who takes the payment therefore also needs `inventory.user`.

A refund needs `pos.manager` and an approval. It creates draft moves back into stock, which the warehouse validates or cancels, depending on whether the goods came back. A cash refund of a sale from a closed session comes out of the session that is open at that till now. With no open session, the server refuses it, so money never leaves a drawer that nobody is counting. See [pos_cash.rs](https://github.com/SpaceCorps/obop/blob/main/src/crates/modules/obop-finance/src/pos_cash.rs).

<figure>
<img src="/blog/point-of-sale-in-obop/sale.png" alt="Real screenshot of a paid sale on a local build, showing tax total, total, the state steps, a note that paid sales cannot be changed and the stock location." width="1200" height="750" style="max-width:100%;height:auto">
<figcaption>Screenshot of a paid sale, which can only be reversed by a refund.</figcaption>
</figure>

## Can an AI agent run the till?

An agent with `pos.user` can prepare sales within its token scopes. Refunding a sale and closing a session are approval actions, so an agent only gets a plan that a person must approve. The [approvals documentation](/docs/agents/approvals/) and [how agents propose and people approve](/blog/how-obop-agents-propose-and-people-approve/) describe this. Paying a sale is not an approval action, so give selling rights only to agents you mean to sell with. The [agent safety page](/docs/agents/safety/) is worth reading first.

## Is it legal to use as a till?

Check before you use it for real sales. The register shows a "Not for fiscal use" badge and says it has no technical security device (TSE). Germany requires one for electronic cash registers under [section 146a of the Fiscal Code](https://www.gesetze-im-internet.de/ao_1977/__146a.html), and the [BSI](https://www.bsi.bund.de/) publishes the technical requirements. Other countries have their own rules. obop does not claim to meet any of them, and this post is not legal advice.

## How do you close a day?

Stop ringing up sales, and finish or cancel any sale that is still a draft. A manager then counts the drawer and enters the amount as closing cash. The session shows the difference between that count and the expected cash. A negative figure means money is missing. When it is not zero, write the reason in the note.

Closing is the step to take slowly. A closed session cannot be reopened or edited. The figure counted becomes the proposal for the next opening cash on the same till, so a wrong count carries into the next shift.

Refunds after closing follow the drawer rule. Suppose a customer returns goods the next morning and was paid in cash. Open a new session at the till first, then refund the old sale. The new session expects that much less cash, while yesterday's closed figures stay as they were.

The server refuses a second open session on the same till, and it refuses to pay a sale that belongs to a closed one. Both rules keep every cash payment in exactly one drawer count.

## How would you try it?

Create a few products with prices, a warehouse location and one till with a tax rate. Open a session, sell to a colleague, refund one sale and close the drawer with a count. Then look at the draft stock moves and validate them. Use invented data while you test.

## What else is missing?

- No offline mode. The register needs the server.
- No card terminal, cash drawer or customer display integration.
- No accounting entries at session close.
- No loyalty points, gift cards or price lists.
- No restaurant features such as tables or kitchen screens.
- A till sells in the instance currency only.

The [retail specification](https://github.com/SpaceCorps/obop/blob/main/docs/spec/retail-commerce-marketing.md) plans offline sales, fiscal adapters and hardware in a later wave. Those are plans with no promised date beyond windows in the document. See the [roadmap](/roadmap/). If you sell online instead, read about the [web shop](/blog/web-shop-and-ecommerce-package/) and the [web shop docs](/docs/web-shop/).

## What to read next

- [Inventory and stock moves](/blog/inventory-and-stock-moves-in-obop/), where the draft moves go.
- [Sales quotations to orders](/blog/sales-quotations-to-orders/), for selling to business customers.
- [Self-hosting obop](/blog/self-hosting-obop-docker-postgresql/).
- [What obop is and is not yet](/blog/what-obop-is-and-is-not-yet/).
