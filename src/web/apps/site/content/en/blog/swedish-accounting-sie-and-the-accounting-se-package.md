---
title: "Swedish accounting in obop: the accounting_se package and SIE files"
description: "What obop offers for Swedish bookkeeping today: the experimental accounting_se package, VAT boxes and SIE 4 import and export. Early, untested against real files."
date: "2026-12-21"
author: "obop"
---

Swedish accounting in obop is an early, experimental feature: a package called `accounting_se` for company data, voucher series and VAT, plus a Rust crate that reads and writes SIE files, the Swedish format for moving books between programs. This post explains what each part does, which commands exist, and what has not been checked. Every fact comes from the specification in the repository and from the code, and the specification itself opens with a list of things nobody has verified.

## What is the accounting_se package?

obop has a general ledger in its Accounting app. It has no country rules of its own, so Swedish parts live in a separate package, [accounting_se](https://github.com/SpaceCorps/obop/blob/main/src/packages/accounting_se.toml). It is marked `experimental`, and the version in the file at the time of writing is 0.2.8. It depends on the general Accounting package and ships no rows, only models.

The models are these: a Swedish company record (name, organisation number, VAT number, F-tax flag, the month the fiscal year starts and the VAT period), voucher series tied to journals, VAT boxes, VAT codes, and a VAT report with one line per box. The design is in [docs/spec/accounting-se.md](https://github.com/SpaceCorps/obop/blob/main/docs/spec/accounting-se.md). Its status line says "Draft 0.1. PROPOSED", and its first paragraph says that nothing in it has been checked against Skatteverket, the Swedish tax agency, or against the official SIE specification.

The work started in our own earlier project, [open-accounting-sweden](https://github.com/SpaceCorps/open-accounting-sweden). The plan is to carry its domain model over as data models and importers, not to port its server code. If you want the general idea of packages first, read [writing an obop module manifest](/blog/writing-an-obop-module-manifest/) and the [apps and modules concept page](/docs/concepts/apps-and-modules/).

<figure>
<img src="/blog/swedish-accounting-sie-and-the-accounting-se-package/apps-accounting-page.png" alt="Real screenshot of the obop site built locally: the Accounting app page with its maturity, version and a short description." width="1200" height="800" style="max-width:100%;height:auto">
<figcaption>Screenshot of the Accounting app page from a local build of this site. The Swedish package builds on this app.</figcaption>
</figure>

## Why is there no Swedish chart of accounts?

The chart is missing on purpose. The specification explains that the BAS chart of accounts and its account names are proprietary, and that decision D34 plus a provenance check in CI reject restricted data in the public tree. So the package contains no account number or account name list. Where a VAT code needs an account, it holds a reference that you fill from your own chart. The owner of BAS publishes information at [bas.se](https://www.bas.se). A later step is meant to take a chart file that you, the licensee, supply.

The same rule shapes starter data. A package cannot ship rows, so the specification lists the VAT boxes and codes taken from the older project (boxes 05, 10 to 12, 21, 22, 30 to 32, 39, 48 and 49, and codes such as S25, S12, S6 and I25) as a list to enter or import. It states that the list is unverified and that which account feeds which box is left out deliberately.

## How does the VAT report work?

A VAT report covers one period and moves through four states: `draft`, `proposed`, `approved` and `filed`. Anyone with the `accounting.user` group, an AI agent included, can propose. Approving and recording a filing need the stricter `accounting.approver` group and a human approval. Approval is refused until the approver confirms that every box was compared with form SKV 4700 and that the mappings are verified. `record_filed` only records that the return went in somewhere else: nothing is sent to Skatteverket from obop. Each box and code also has a `review` state that starts at `unverified`. This is the same pattern described in [how obop agents propose and people approve](/blog/how-obop-agents-propose-and-people-approve/).

Amounts are integers in öre, and rates are in basis points, so 2500 means 25.00 percent. There are no floating point numbers.

The command `vat_computation.compute` fills a draft report from the posted ledger. Moves in the states `posted` or `reversed` inside the period count, drafts and cancelled moves do not. A tax shared by a line and a code decides the box. The command refuses, in words, when a code maps to no box or an amount lands in a box marked not used. A `dry_run` writes nothing, and an agent may only dry-run. It is tested on an invented chart on memory storage only, and the specification notes there is no CLI verb or UI button for it yet.

## What is a SIE file?

SIE is the open Swedish format for exchanging accounting data between programs from different vendors. The [Wikipedia article on SIE](https://en.wikipedia.org/wiki/SIE_%28file_format%29) gives the history and the file types, and [Fortnox](https://www.fortnox.se/fortnox-foretagsguide/ekonomisk-ordlista/sie-fil), a Swedish accounting vendor, has a short glossary entry. Type 4 holds opening and closing balances and all vouchers for a year. It is a plain tagged text file with records such as `#KONTO`, `#IB`, `#UB`, `#RES` and `#VER`, written in the old [code page 437](https://en.wikipedia.org/wiki/Code_page_437) with CRLF line ends.

The crate [obop-sie](https://github.com/SpaceCorps/obop/tree/main/src/crates/kernel/obop-sie) has no dependencies. It has a data model, an `export` function, a `parse` function and a CP437 codec. Money is `i64` in öre. A test in [roundtrip.rs](https://github.com/SpaceCorps/obop/blob/main/src/crates/kernel/obop-sie/tests/roundtrip.rs) checks that parsing an exported file and exporting it again gives the same bytes. The crate says in its own header that the layout follows the commonly documented format and has not been checked against the official 4B and 4C specification. The export code was ported from our earlier project, and the importer is new.

<figure>
<img src="/blog/swedish-accounting-sie-and-the-accounting-se-package/diagram-sie-round-trip.png" alt="Diagram, not a screenshot: posted moves go through obop sie export to a SIE file, then through obop sie import with dry run and post options, followed by the checks." width="1200" height="630" style="max-width:100%;height:auto">
<figcaption>A diagram drawn for this post from section 4 of the accounting-se specification.</figcaption>
</figure>

## How do I export and import with obop?

Two commands exist, and both take the usual `--db` and `--token` options (see the [CLI reference](/docs/reference/cli/)):

```bash
obop sie export --year 2026 --out 2026.se
obop sie import 2026.se --dry-run
```

Export takes the posted moves of the fiscal year that starts in that year, or else twelve months from the start month in the company record. It writes the file and prints counts and a SHA-256 hash. The company name and organisation number come from the Swedish company record when the package is installed. For a sole trader the organisation number is a personal identity number, so the file then holds personal data.

Import parses the file first. An unbalanced voucher, a duplicate series and number, or a voucher on an account the file does not declare is refused before anything is written. Each voucher becomes a draft move with the series and number kept in `reference`, for example `A17`. New accounts need a confirmed type, taken from the file's `#KTYP` or from the class of the account number. A re-run creates nothing, and after a real run the totals per account are compared with the file. A difference fails the run.

`--post` posts the vouchers one at a time as the signed-in person, which needs `accounting.approver`; an agent or a scoped token is refused. REST and MCP callers get the same functions as `sie_exchange.export` and `sie_exchange.import`, and an agent may only dry-run the import. See [the REST API post](/blog/obop-rest-api-and-openapi/) and the [agent approvals page](/docs/agents/approvals/).

## What is not covered?

Quite a lot, and the specification lists it. The import skips opening balances (`#IB`), because there is no opening entry model, and also dimensions and objects, `#SRU`, `#VALUTA`, `#KSUMMA` and other years. It always lists what it skipped. Exported accounts need numeric codes.

The tests use generated files only. The format has never been run against Fortnox, Visma or a real accountant's tool. Payroll and the AGI file are only a data model in a separate contributed package, described in [payroll-se.md](https://github.com/SpaceCorps/obop/blob/main/docs/spec/payroll-se.md), with every rate marked unverified. Immutable vouchers with a hash chain are not built; the specification says they wait on a kernel change. For how the ledger already refuses edits to posted entries, read [books protected by the database](/blog/books-protected-by-the-database/).

An importer for the older project's SQLite file also exists, `obop import oas`, for company, accounts, vouchers, customers and receipts. It too has only met generated data. The [roadmap](/roadmap/) says in plain words that the Swedish package is experimental and that nothing in it has been checked against the tax authority.

<figure>
<img src="/blog/swedish-accounting-sie-and-the-accounting-se-package/docs-cli-reference.png" alt="Real screenshot of the CLI reference page of the obop documentation, built and served locally; it lists the global options of the obop command." width="1200" height="800" style="max-width:100%;height:auto">
<figcaption>Screenshot of the CLI reference page from a local build of this site. The sie commands are described in the repository specification, not on this page.</figcaption>
</figure>

## Where can I see it explained?

For the practical side of moving books with a SIE file between two Swedish programs, this video is in Swedish: [Byt från Fortnox: flytta bokföringen med en SIE-fil](https://www.youtube.com/watch?v=o1b-15dZWxw), by Kronklar on YouTube. It is not an obop video and shows another product.

## What to read next

- [E-invoicing for Germany and Sweden](/blog/e-invoicing-for-germany-and-sweden/): the law and the first design previews.
- [Books protected by the database](/blog/books-protected-by-the-database/): how posted entries stay fixed.
- [The invoicing app and gapless numbers](/blog/invoicing-app-gapless-numbers/).
- [German localisation pack](/blog/german-localisation-pack-datev-gobd-xrechnung/): the other country plan, with its own licence question.
- The [Accounting app](/apps/accounting/) and the [FAQ](/docs/reference/faq/).
