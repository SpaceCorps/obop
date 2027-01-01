---
title: "Subscription management in obop: plans, trials and renewals"
description: "Subscription management in obop: plans, trial to cancelled, monthly amounts, approval to cancel, and why no invoice is created for you yet."
date: "2026-12-29"
author: "obop"
---

Subscription management answers two questions: who pays you on a repeating basis, and when the next invoice is due. This post shows how the obop Subscriptions package records plans and customer subscriptions, how the states work and what it leaves to you. Know this before anything else: it does not create invoices.

## What does the Subscriptions package hold?

The package is [subscriptions.toml](https://github.com/SpaceCorps/obop/blob/main/src/packages/subscriptions.toml), version 0.4.0, marked beta. It has two models, plans and subscriptions, and uses the base package for customers. The [app page](/apps/subscriptions/) says the same in brief.

```bash
obop modules install-from subscriptions
```

A plan has a name, a code, an interval (monthly, quarterly or yearly), a price, a number of trial days and an active flag. The flag is only a label: nothing checks it when you pick a plan. Trial days are stored on the plan, but the trial end date on a subscription is a field you fill in.

<figure>
<img src="/blog/subscriptions-in-obop/plans.png" alt="Real screenshot of the plan list on a local build with sample data: yearly, quarterly and monthly plans with code, price and trial days." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of three invented plans.</figcaption>
</figure>

A subscription links a customer to a plan. It takes the plan's price and interval unless you give your own, starts today with one seat, and uses the instance [currency code](https://en.wikipedia.org/wiki/ISO_4217) unless you set another. For background on the model, see the [subscription business model](https://en.wikipedia.org/wiki/Subscription_business_model). The video [Subscription Business Models - 6 Types You Should Know](https://www.youtube.com/watch?v=hYG0tuYuzKU) by Uscreen on YouTube gives examples. It comes from a company with its own product and is not about obop.

The quick filters follow the same ideas. Trial ends this week shows trials that are about to end, so someone can talk to the customer and activate or cancel. There is also a calendar of next invoice dates, coloured by plan, and a report of monthly amounts by plan and state. A warning appears as a trial end or next invoice date comes within a week. These are views of what you typed, and nothing acts on them.

## How do the states work?

A subscription is in trial, active, past due or cancelled. Every new one starts in trial, and the server refuses to create one in another state. Activate moves it to active. Mark past due flags a failed payment, and recover brings it back. Each of those is a person or script saying so: obop does not collect money or notice a failed payment in this package.

<figure>
<img src="/blog/subscriptions-in-obop/board.png" alt="Real screenshot of the subscription board on a local build with sample data: trial, active, past due and cancelled columns with monthly totals." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of the board. The total above each column is in monthly amounts.</figcaption>
</figure>

Cancel has three forms, from trial, active or past due, shown as one button. All three need approval. An agent calling one gets a plan and nothing changes until a person approves it; see the [approval loop](/docs/agents/approvals/). After cancellation the record is frozen. Only the cancel reason can still be written. A returning customer needs a new subscription.

## How is the monthly amount calculated?

Adding monthly, quarterly and yearly prices together gives a meaningless number. So each subscription also has a monthly amount: a quarterly amount is divided by three and a yearly one by twelve. In the test data, 300 euros a quarter and 1,200 euros a year both showed as 100 euros a month.

The board and report add those monthly figures per column. Read the columns separately. The cancelled column still has a total, and you should not add it to your [recurring revenue](https://en.wikipedia.org/wiki/Revenue_stream). The figure is also not [revenue recognition](https://en.wikipedia.org/wiki/Revenue_recognition) or an accounting report.

There is a second trap. Seats are recorded, but the amount is not multiplied by them. A subscription with five seats on a 49 euro plan shows 49 euros unless you enter the total yourself. Type the full amount you bill per interval into the recurring amount.

## Where are the invoices?

The next invoice date is typed by hand. No invoice is made from a subscription, and the date does not move forward when you bill. The field description in the package says to make the invoice in Invoicing.

The Invoice due filter helps. It lists subscriptions that are not cancelled and whose next invoice date is today or earlier. A working routine is:

1. Open Invoice due once a week.
2. Make each invoice in the [Invoicing app](/blog/invoicing-app-gapless-numbers/).
3. Set the next invoice date to the following period.

<figure>
<img src="/blog/subscriptions-in-obop/past-due.png" alt="Real screenshot of one past due subscription open on a local build with sample data, with a recover button and the monthly amount." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of a past due subscription. A person marked it, and a person recovers it.</figcaption>
</figure>

There is no [dunning](https://en.wikipedia.org/wiki/Dunning_%28process%29) sequence: no reminder is sent and no retry happens. Past due is a label that helps you see whom to contact.

## What does a worked example look like?

The screenshots use five invented customers on three plans. One is in trial on the monthly plan. One pays quarterly and its next invoice date was yesterday, so it appears under Invoice due and the board marks the date in red. One pays monthly and is active. One was marked past due after an imagined failed payment. One yearly hosting customer was cancelled, and after that an attempt to change the seats was refused while a cancel reason was accepted.

The monthly column totals followed from the states: the two active subscriptions added up to 149 euros a month, made of 100 for the quarterly one and 49 for the monthly one. The trial and past due columns each showed 49 euros. Decide which of those columns you count as income before you quote a number to anyone.

Note what did not happen. The quarterly customer's overdue date produced no invoice and no message. It only became visible to someone who looked.

## How do you use it from the API or an agent?

The same commands work in the back office, over the [REST API](/docs/reference/rest-api/), over [MCP](/docs/agents/mcp/) and from the CLI. To create a subscription:

```bash
curl -s -X POST http://127.0.0.1:8080/api/subscriptions_subscription/create \
  -H "Authorization: Bearer $TOKEN" -H 'content-type: application/json' \
  -d '{"customer_id":"<party id>","plan_id":"<plan id>",
       "next_invoice_on":"2027-02-01","state":"trial"}'
```

A script can list what is due and prepare a summary. An assistant with `subscriptions.manager` can activate a subscription or mark it past due without approval, but cannot cancel it alone. If those two steps should also stay with people, give the assistant `subscriptions.user` for reading only. See [agent tokens](/docs/agents/tokens/) and [permission groups](/docs/concepts/permission-groups/).

## What is missing?

- No automatic invoices, payment collection or retries.
- No proration, upgrades or downgrades with calculated credit.
- No renewal reminders or price-change notices.
- No customer self-service portal.
- No history of monthly recurring revenue over time.

The [sales and CRM specification](https://github.com/SpaceCorps/obop/blob/main/docs/spec/sales-crm.md) designs a billing engine, proration and a revenue ledger for a later wave, building on a portal and payment providers. None of that is in this package. Check the [roadmap](/roadmap/) before you plan around it.

If you sell to consumers, cancellation rights and price-change notices depend on your country. obop does not decide that for you.

It fits a small business with a handful of recurring agreements that makes invoices by hand, not one that needs hundreds of automatic charges a month. Keep customer data to what you need, as [data protection principles](https://gdpr-info.eu/art-5-gdpr/) require.

## What to read next

- [The Invoicing app and its number series](/blog/invoicing-app-gapless-numbers/).
- [Sales quotations to orders](/blog/sales-quotations-to-orders/).
- [Contacts and products](/blog/contacts-and-products-base/).
- [What obop is and is not yet](/blog/what-obop-is-and-is-not-yet/).
