---
title: "Import Open Accounting Sweden books into obop"
description: "Use obop import oas to move accounts, vouchers, receipts and invoices from an open-accounting-sweden SQLite file, with a dry run and a trial balance check."
date: "2026-12-24"
author: "obop"
---

You can import books from [open-accounting-sweden](https://github.com/SpaceCorps/open-accounting-sweden) (OAS) into obop with one command, `obop import oas`. It reads the OAS SQLite file, writes obop records and compares the trial balance afterwards. This post shows a run on invented data, what moves and what stays behind.

It is an early feature. The repository says it has been tested against generated data only, never a real OAS file.

## What does the importer move?

It moves the company, accounts, voucher series as journals, vouchers with their entries, customers, receipts with the file and its SHA-256, projects, tracked time, and issued invoices and credit notes. The last four need the projects, timesheets and invoicing apps. The code is in [obop-import-oas](https://github.com/SpaceCorps/obop/tree/main/src/crates/modules/obop-import-oas), and the design is section 5 of the [Swedish accounting specification](https://github.com/SpaceCorps/obop/blob/main/docs/spec/accounting-se.md).

It is a command line tool for an operator. There is no REST or MCP version. It runs as the signed-in person, so every permission and limit applies. See the [CLI reference](/docs/reference/cli/) and, for the SIE route instead, [SIE 4 and the accounting_se package](/blog/swedish-accounting-sie-and-the-accounting-se-package/).

## How do you run it?

Install the packages you need, sign in and do a dry run first. A token is required, given with `--token` or the `OBOP_TOKEN` variable.

```bash
obop import oas --from oas.db --dry-run --default-account-types
```

A dry run writes nothing. It lists what would be created, what is not imported, and which columns have no obop field. On our small made-up file it listed one company, six accounts, two journals, four moves and one customer. It also counted an employee, a bank transaction and an audit log row as not imported.

Add `--documents DIR` to import receipts. Each file is hashed and compared with what OAS recorded; a mismatch or a missing file stops the run before anything is written.

<figure>
<img src="/blog/import-open-accounting-sweden-into-obop/diagram-import-steps.png" alt="Diagram, not a screenshot: read the file, run the preflight, write records, optionally post, then compare the trial balance." width="1200" height="630" style="max-width:100%;height:auto">
<figcaption>Diagram of one run.</figcaption>
</figure>

## Why must you confirm account types?

OAS has four account kinds. obop has twelve account types, so the mapping loses information. The importer refuses to run until you either accept the built-in table with `--default-account-types` or give your own with `--account-types FILE`, one `number,type` line per account.

The built-in table uses ranges by Swedish chart class and is marked unverified in the code. Read the printed mapping before you accept it. For the Swedish chart of accounts, the source to check against is the [BAS organisation](https://www.bas.se/), and bookkeeping rules come from [Bokföringsnämnden](https://www.bfn.se/).

<figure>
<img src="/blog/import-open-accounting-sweden-into-obop/chart-of-accounts.png" alt="Real screenshot of the obop chart of accounts on a local build after importing invented data: six accounts with their mapped types." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot after the import, with invented accounts.</figcaption>
</figure>

## What happens to posted history?

This is the hard part. obop starts every entry as a draft, and posting needs the `accounting.approver` group. So the importer creates each voucher as a draft move, in OAS order, and keeps the OAS series and number, such as A17, in the reference field.

With `--post` it then runs the real post action, one voucher at a time, as you. An agent, or a token narrowed by scopes, is refused. That fits the rule that [agents propose and people approve](/blog/how-obop-agents-propose-and-people-approve/). Note the numbering: obop gives each posted entry a new gapless number, and its year is the year of the posting, not of the voucher date. The voucher date and the OAS number stay on the move.

On our made-up file, the run ended with this line:

```text
verified: trial balance equals OAS: 6 account(s), 4 move(s), 9 line(s),
total debit 7580000 = total credit 7580000 (minor units), all posted
```

The check compares per account debit and credit totals with the totals OAS computes from the same file. A difference fails the run. The amounts are öre, so 7580000 is 75,800 kronor.

<figure>
<img src="/blog/import-open-accounting-sweden-into-obop/journal-entries.png" alt="Real screenshot of four posted journal entries on a local build with OAS series journals and amounts in SEK, from invented data." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of the posted entries. We set the currency of the two imported journals to SEK before taking it.</figcaption>
</figure>

A note from our test: the journals we imported had no currency, so the list showed euro signs. The importer now sets SEK on the journals it creates. Keep the books of the instance in SEK too, with `OBOP_CURRENCY=SEK` or the currency in Customize: no amounts are converted, and obop refuses to book an invoice or match a bank transaction in another currency than that of the books. The report warns you when the two differ.

## Is the OAS hash chain kept?

The chain is checked, not carried over. Before reading, the importer verifies that voucher numbers have no gaps and that each hash matches. A broken chain is refused unless you pass `--allow-broken-chain`, and a voucher that does not balance is always refused. obop records have different ids and no such chain, so the last hash of each series is stored in an import record to show where the books came from.

## Can you run it twice?

Yes. Every record the importer makes has an entry in a shared import map, so a second run creates only what is missing. It refuses if an imported voucher has changed in the file. That also lets you import as drafts first and add `--post` later. The same map is used by other imports, and you can query it with `obop import-map search`.

## How do invoices and time come across?

Projects become obop projects, active or done, with the customer matched by name. An obop time entry belongs to a task, so each project gets one task for each activity that has time on it. Time is stored in whole minutes on the local day it started, with you as the worker. Running and deleted entries are not imported and are counted in the report. An entry longer than 1440 minutes stops the run. Time that was not invoiced arrives as a draft, to be submitted and approved like any other.

Issued invoices and credit notes keep their OAS numbers, such as F12 and K7. They do not go through the normal `invoice.post` action, which would give them new numbers and book them a second time. The importer creates each draft and then closes it in one batch, only with `--post` and only if you hold `invoicing.manager`. Without that, invoices and the time they billed wait, and the report says so. A line with a fractional quantity becomes one unit at the line amount, with the original figures in its text. A posted invoice carries the customer's name and VAT number as OAS printed them, and a credit note names the invoice it credits. VAT rate, amounts, service date, notes and the printed address, which an obop invoice has no field for, are kept in a separate record that has no page or command yet.

OAS does not record which invoice a payment was for. An invoice that was paid long ago therefore still lists as open in obop, and bank matching offers it, so do not book a payment again that an imported voucher already books.

Afterwards the importer compares the number, state and net amount of every invoice, and the minutes and billing link of every time entry, with the file. A difference fails the run.

## What is not imported?

The report always lists it with row counts:

- Employees and payroll.
- Bank transactions and matches.
- VAT configuration, which an approver enters and verifies in `accounting_se`.
- Unapproved drafts, unless you add `--drafts`. They then arrive as draft entries in a journal of their own, which the importer never posts.
- The audit log, user accounts and tokens.

Correcting vouchers come in as ordinary entries with a note, not as reversal pairs. A customer is matched to an existing contact only when exactly one contact and one OAS customer have exactly that name, and that contact is not changed. For the customers it creates, organisation numbers and addresses go into notes, because the contact record has no fields for them. Invoices keep their OAS number and are posted only with `--post`. A closed fiscal year is not opened by the importer, and that case is untested. Rules on archiving and moving books between systems are unverified, so keep the OAS file and printed invoices as your originals. Read [what protects the books](/blog/books-protected-by-the-database/) and [backups and restore](/blog/backups-restore-and-migrations/) before you touch real data.

A short refresher on the check the importer makes is [The TRIAL BALANCE Explained by Accounting Stuff](https://www.youtube.com/watch?v=3_PfoTzSCQE). The file itself is a plain [SQLite](https://sqlite.org/fileformat2.html) database, opened read only.

## What to read next

- [Swedish accounting: SIE and accounting_se](/blog/swedish-accounting-sie-and-the-accounting-se-package/)
- [Agent tokens, scopes and revocation](/blog/obop-agent-tokens-scopes-and-revocation/)
- [Self-hosting obop](/blog/self-hosting-obop-docker-postgresql/) and [getting started](/docs/getting-started/)
- The [roadmap](/roadmap/)
- The source on [GitHub](https://github.com/SpaceCorps/obop)
