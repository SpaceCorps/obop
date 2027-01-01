---
title: "Expense claims in obop: submit, approve and pay with receipts"
description: "Expense claims in obop: draft, submit, approve and pay, receipt files, who sees what, why you cannot approve your own claim, AI agent approvals and the limits."
date: "2026-12-27"
author: "obop"
---

Expense claims are how a business pays people back for what they bought for it. The obop Expenses package covers one claim from draft to paid, with a receipt attached and a second person deciding. This post explains the fields, the states, the permissions, what an AI agent may do and what is missing.

## What is in an expense claim?

The package is one file, [expenses.toml](https://github.com/SpaceCorps/obop/blob/main/src/packages/expenses.toml). Version 0.6.0 is marked beta. It adds one model, the claim. A claim holds a description, an amount, a category, the date of the purchase, the person who claims and a currency. The categories are travel, meals, lodging, supplies, software and other.

Each claim gets a number such as EXP-2026-0042, and the series starts again each year. A new claim starts with you as the employee, today as the date and the currency of the instance, written as an [ISO 4217](https://en.wikipedia.org/wiki/ISO_4217) code. Amounts are stored in minor units, such as cents.

A claim can carry its [receipt](https://en.wikipedia.org/wiki/Receipt) as a file, either a photo or a PDF scan. The file is served only as a download to people who may read the claim. There is also a free text note for where the paper is kept.

```bash
obop modules install-from expenses
```

That command installs the package from the catalogue with three groups: `expenses.user`, `expenses.manager` and `expenses.finance`. See [apps and modules](/docs/concepts/apps-and-modules/) and the [CLI reference](/docs/reference/cli/).

<figure>
<img src="/blog/expense-claims-in-obop/board.png" alt="Real screenshot of the Expenses board on a local build with sample data, with claims in draft, submitted, approved and paid columns and a total for each column." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of a local instance with invented claims.</figcaption>
</figure>

## Which states does a claim pass through?

A claim is draft, submitted, approved, paid or refused. Named actions move it:

- **submit** sends a draft for approval and records who submitted it.
- **approve** accepts a submitted claim. It needs `expenses.manager`.
- **refuse** rejects a submitted claim. It needs `expenses.manager`, and a refused claim can no longer be changed.
- **pay** records that the money went out. It needs `expenses.finance`.
- **withdraw** takes a submitted claim back to draft so you can correct it.

Once a claim is submitted, its amount, date, category and description are fixed. What the approver saw is what gets approved. Only the receipt, the receipt note and the payment details can still change.

The pay action does not move money. It marks the claim paid and writes today as the paid date unless you gave one. You make the bank transfer yourself and can record its reference on the claim.

<figure>
<img src="/blog/expense-claims-in-obop/claim.png" alt="Real screenshot of a submitted claim on a local build, showing the state steps, a note that submitted claims cannot be changed, and Approve and Withdraw buttons." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of a submitted claim waiting for a manager.</figcaption>
</figure>

For a general walk through how claims are usually handled, watch [Employee Expense Claims and how to manage them](https://www.youtube.com/watch?v=tZqlNvPuZJY) by the channel Now Explain! on YouTube. It is not about obop.

## Can you approve your own claim?

Not by default. The server refuses when the approver is the person named on the claim or the person who submitted it. So a claim written for a colleague needs a third person. This is a small [separation of duties](https://en.wikipedia.org/wiki/Separation_of_duties) rule that does not depend on the screen: it applies to direct calls, to approved agent plans and to updates that try to change the state.

A company of one, or a very small team, can turn the rule off. The setting is called `allow_self_approval`, it sits under Settings in the Expenses app, and only an administrator may change it. The code is in [expense_policy.rs](https://github.com/SpaceCorps/obop/blob/main/src/crates/modules/obop-finance/src/expense_policy.rs), with tests in [expense_policy_tests.rs](https://github.com/SpaceCorps/obop/blob/main/src/crates/obop/tests/workflows/expense_policy_tests.rs).

## Who can see which claims?

An employee sees and edits only their own claims. Holders of `expenses.manager` or `expenses.finance` see all of them. This is a row rule, and not every obop app has one; the [permission groups page](/docs/concepts/permission-groups/) lists which do.

The amount and the receipt are classed as financial personal data. An [AI agent](/docs/agents/) sees protected fields masked unless its token allows more, as described in [masking personal data](/blog/masking-personal-data-from-ai-agents/) and the [data classes docs](/docs/concepts/data-classes-and-masking/). Treat receipts with care: a pharmacy slip can say more about a person than the amount does.

## What can an AI agent do with expenses?

Within its token scopes, an agent can create drafts and prepare claims. Approving, refusing and paying are approval actions. When an agent calls one of them, it gets a plan and nothing changes until a person approves it. Setting the state through a plain update also produces a plan. The [approvals documentation](/docs/agents/approvals/) and [how agents propose and people approve](/blog/how-obop-agents-propose-and-people-approve/) explain the loop, and [token scopes](/blog/obop-agent-tokens-scopes-and-revocation/) explains how to limit an agent.

Workflow tests check this path for approve and refuse, in [model_tests.rs](https://github.com/SpaceCorps/obop/blob/main/src/crates/obop/tests/workflows/model_tests.rs). Automated tests are not the same as daily use in a real business.

## How do you find and total claims?

The app opens on a board grouped by state. Claims that were refused are left out by default, so the totals do not include money that is not owed. Quick filters show My claims, To approve and To pay. There are also list, calendar, pivot and graph views, and the report sets employees against categories with the amount as the measure. The list can be exported to CSV.

<figure>
<img src="/blog/expense-claims-in-obop/list.png" alt="Real screenshot of the expense claim list on a local build, with claim numbers, dates, employees, amounts, states and a total row." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of the list view with yearly claim numbers and a total.</figcaption>
</figure>

## How does a claim run from the command line or API?

Every step on the screen is also a command, so scripts and agents use the same rules. A claim is created with `expenses_expense.create`, giving a description, an amount in minor units and a category. Then `expenses_expense.submit`, `approve` and `pay` move it along. Over REST these are `POST /api/expenses_expense/create` and so on, as the [REST reference](/docs/reference/rest-api/) describes.

A refusal is not silent. If you try to change the amount of a submitted claim, the server answers that the record can no longer be changed and names the fields that still can. If you try to approve your own claim, it says that someone else has to approve it. Both messages came from the sample instance used for the screenshots in this post.

If you made a mistake before approval, withdraw the claim, correct it and submit it again. After approval or refusal there is no way back to draft. A refused purchase that should be paid after all needs a new claim.

## What is missing?

- One amount per claim. There are no expense lines, so a trip with a hotel and a train is two claims.
- No tax field, no [per diem](https://en.wikipedia.org/wiki/Per_diem) and no mileage rates. Trips are a separate thing in the [mileage app](/blog/obop-mileage-app-gps-trip-tracking/).
- No spending limits or policy checks, and no reading of receipts by AI.
- No accounting entry and no bank payment. The package does not post to the books.
- No company card feeds and no cash advances.
- One approval step, with no chain of approvers by amount.

The [people specification](https://github.com/SpaceCorps/obop/blob/main/docs/spec/people.md) describes a much wider design, with lines, rate tables and a draft vendor bill after approval. It is a specification, not what the package does today. See the [roadmap](/roadmap/).

## How would you start?

Install the package, give staff `expenses.user`, one or two people `expenses.manager` and whoever pays `expenses.finance`. Make sure nobody is the only person who can approve their own claims. Submit one real claim with a photo, approve it as another user and record the payment. Then check the total against your bank statement. If you run the server yourself, set up [backups](/blog/backups-restore-and-migrations/) first, because receipts are records you may need later, and read [file storage options](/blog/obop-file-storage-options/) to decide where the files live.

## What to read next

- [Projects and timesheets](/blog/projects-and-timesheets-in-obop/), for the hours behind the costs.
- [Purchase orders](/blog/purchase-orders-in-obop/), for what the business orders directly.
- [Books protected by the database](/blog/books-protected-by-the-database/).
- [What obop is and is not yet](/blog/what-obop-is-and-is-not-yet/).
