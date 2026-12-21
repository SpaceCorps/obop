---
title: "Books protected by the database: balance, immutability and gapless numbers"
description: "Why obop wants its books protected by PostgreSQL, not only by application code: the design for balance, immutability and gapless numbers, and what is built today."
date: "2026-12-19"
author: "obop"
---

Accounting books are protected by the database when the database itself refuses an entry that does not balance, a change to a posted record, or a hole in the invoice numbers, whatever program sends the write. This is one of the design commitments of obop, and this post explains the idea, the rules the specification lists, and, just as important, how much of it exists today. The honest answer is that part of it is built in the application layer, one piece is built as a PostgreSQL trigger, and the rest is design. The sources are the finance specification, the architecture document, the decision register and the code.

## Why not just check in the application?

Application code checks a rule only on the paths that call it. A bulk import, an admin script or a bug can write around it. A database constraint is checked for every writer. That is the argument of the repository's [architecture document](https://github.com/SpaceCorps/obop/blob/main/docs/ARCHITECTURE.md), section 6.4, and decision D30 in the [decision register](https://github.com/SpaceCorps/obop/blob/main/docs/DECISIONS.md), which is marked binding: balance, immutability, locks and numbering are to be enforced in PostgreSQL.

The rules are the old ones of [double-entry bookkeeping](https://en.wikipedia.org/wiki/Double-entry_bookkeeping). An entry is a set of debit and credit lines, the debits must equal the credits, and a posted entry is never edited: a mistake is corrected by a reversing entry. If you like the database side of this, [Joran Dirk Greef of TigerBeetle on the double-entry accounting database](https://www.youtube.com/watch?v=QwXddaB8tj0), a conversation on Shawn Wang's channel, is a talk about a database built for exactly this idea. obop is not related to it and does not use it.

## What does the design say?

The [finance specification](https://github.com/SpaceCorps/obop/blob/main/docs/spec/finance.md) is a draft, dated 2026-10-01, and lists numbered invariants with the mechanism for each. A few examples:

- **Balance.** A posted entry balances and is not empty, enforced by a deferred constraint trigger on the entry, run once per posting. A [deferred constraint](https://www.postgresql.org/docs/current/sql-set-constraints.html) is checked at commit, so lines can be inserted one at a time inside the transaction.
- **Immutability.** Posted rows change only in a short list of reconciliation columns, through [BEFORE UPDATE and DELETE triggers](https://www.postgresql.org/docs/current/sql-createtrigger.html), with delete and truncate [revoked](https://www.postgresql.org/docs/current/ddl-priv.html) from the runtime role. States move only from draft to posted to reversed.
- **Lock dates.** No posting at or before a lock date without a live exception, and a hard lock date that only moves forward.
- **Gapless numbers.** A counter row per journal and fiscal year, locked during the posting transaction, with the number taken late, just before commit.
- **A hash chain.** Each posted entry carries a SHA-256 hash of the previous hash and its own fields, so tampering shows in a [hash chain](https://en.wikipedia.org/wiki/Hash_chain) check.

The architecture document adds the role split: an owner role for schema changes and a runtime role without DDL, so a stolen runtime credential cannot drop a trigger. That is decision D77, which the register marks PROPOSED. All of this is the plan for the Accounting module in wave 1, targeted for 2027, and a target is not a promise. The [roadmap](/roadmap/) says the same.

<figure style="margin:1.5rem 0">
<img src="/blog/books-protected-by-the-database/apps-accounting-page.png" alt="Screenshot of the Accounting app page on the obop website, captured from a local build: maturity Beta, version 0.7.0, and the text that a posted entry is corrected by reversing it." width="1100" height="800" loading="lazy" style="max-width:100%;height:auto">
<figcaption>The Accounting app page, captured from a local build of the site. A real page, not a design preview.</figcaption>
</figure>

## What is built today?

The Accounting package, version 0.7.0, is marked Beta and is a declarative package, [packages/accounting.toml](https://github.com/SpaceCorps/obop/blob/main/src/packages/accounting.toml). It declares the rules instead of writing triggers:

- The action that posts an entry asserts that the total debit is above zero and equals the total credit, with the messages "The entry has no amount" and "The entry does not balance".
- A guard on the entry says that posted, cancelled and reversed entries cannot be changed, except the narration, and that an entry dated in a closed accounting period cannot be changed either. The message tells the user to reverse a posted entry to correct it. A guard on the lines says the same for children of a frozen entry.
- The entry number is a sequence with the format `JE/{year}/{seq:05}`, assigned on posting, gapless, and reset every year.

The guard is real code. D77 says that since 2026-11-15 the `[model.guard]` key and a command-layer check are built, answering 409 with the code `immutable_record`, on every storage backend, with built-in guards on sales and invoicing. The refusal type is in [crates/kernel/obop-storage-pool/src/refusal.rs](https://github.com/SpaceCorps/obop/blob/main/src/crates/kernel/obop-storage-pool/src/refusal.rs) and the request guard is in [guard.rs](https://github.com/SpaceCorps/obop/blob/main/src/crates/kernel/obop-storage/src/guard.rs). The same decision says what is not built: no trigger for it, no guard rows in the database, and no role split.

## What is enforced by PostgreSQL today?

One thing, and it matters. On PostgreSQL the change history table, `obop_record_change`, is protected by triggers. The code in [pg_hist.rs](https://github.com/SpaceCorps/obop/blob/main/src/crates/kernel/obop-storage/src/pg_hist.rs) installs a function that raises "obop_record_change is append-only" on any update, delete or truncate unless maintenance mode is switched on by the table's owner. So the log of changes has a database-level guard, while the business records still rely on the command layer.

The reason is structural. Records in obop are stored as JSON documents, and the roadmap lists "a schema manager with typed columns" under not built. A deferred balance trigger needs typed amount columns to sum. Until they exist, the specification's trigger list cannot be turned on as written. Module-owned SQL tables are a separate, proposed track in D99.

## How do gapless numbers work now?

Numbers come from a counter record per model, field and period, read and written in the same transaction as the record, so a failed posting uses no number and two parallel postings cannot share one. A plain database sequence would not do this, because the [PostgreSQL documentation for CREATE SEQUENCE](https://www.postgresql.org/docs/current/sql-createsequence.html) says a value taken by a transaction that rolls back is not returned. The invoice side is covered in the post on [the Invoicing app and its gapless yearly number](/blog/invoicing-app-gapless-numbers/). `gapless` also forbids deleting a record that holds a number. The spec's extra layers, a unique backstop on the number and a nightly gap report, are not described as built.

<figure style="margin:1.5rem 0">
<img src="/blog/books-protected-by-the-database/diagram-design-vs-built.png" alt="Diagram, not a screenshot: on the left the design, with balance triggers, immutability triggers, a locked counter, a hash chain and a role split; on the right what is built, with a balance assertion at posting, a command-layer guard, a counter record, an append-only history trigger and no hash chain over entries yet." width="1100" height="420" loading="lazy" style="max-width:100%;height:auto">
<figcaption>A diagram of the design next to what is built, based on the specification, decision D77 and the code. It is not a screenshot.</figcaption>
</figure>

## What should you tell an auditor today?

Say what the documents say. The README lists the database-protected books among its design commitments and adds that the Status section says what exists. The Accounting app computes totals of its own lines and numbers from a series, but tax amounts are typed in by hand, and the only bundled country package is experimental and has not been checked against a tax authority. The roadmap page still describes a posted entry as editable and a closing as a label; the package has since added the guards described above, so the page is older than the package. Either way, treat the books as early software. Back them up and drill the restore, as the post on [backups, restore drills and migration gates](/blog/backups-restore-and-migrations/) describes, and keep your accountant in the loop.

Agents stay outside this boundary. They draft, and a person posts, as shown in [how agents propose and people approve](/blog/how-obop-agents-propose-and-people-approve/). The shared model under all of it is in the post on [the one shared data model](/blog/obop-data-model-one-shared-model/).

## What to read next

- The [Accounting app page](/apps/accounting/) and the [Invoicing app page](/apps/invoicing/).
- Section 6.4 of the [architecture document](https://github.com/SpaceCorps/obop/blob/main/docs/ARCHITECTURE.md) and the invariants in the [finance specification](https://github.com/SpaceCorps/obop/blob/main/docs/spec/finance.md).
- The [README](https://github.com/SpaceCorps/obop/blob/main/README.md), for the design commitments in one list.
- [Security and privacy](/docs/reference/security/) and the [roadmap](/roadmap/).

<figure style="margin:1.5rem 0">
<img src="/blog/books-protected-by-the-database/apps-invoicing-page.png" alt="Screenshot of the Invoicing app page on the obop website, captured from a local build of the site." width="1100" height="800" loading="lazy" style="max-width:100%;height:auto">
<figcaption>The Invoicing app page, captured from a local build of the site. A real page, not a design preview.</figcaption>
</figure>
