---
title: "German localisation pack for obop: XRechnung, DATEV and GoBD plans"
description: "How obop plans its German pack: SKR03/04 charts, VAT returns, DATEV and GoBD exports and e-invoices. What is planned, what is blocked, and what exists today."
date: "2026-12-20"
author: "obop"
---

The German localisation pack is obop's first country pack, and as of today it is a plan, not a release. This post explains what a pack is, what the German one is meant to contain (a chart of accounts, VAT returns, DATEV and GoBD exports, and XRechnung e-invoices), which part is blocked on a licence question, and what already exists in the code. The facts come from the localisation document and the finance spec in the repository; where a date appears, it is a target.

## What is a localisation pack?

obop's core stays generic. Everything one country adds sits in a package of kind `pack`: data such as charts, tax templates, report definitions and code lists; formulas stored as data; and, in the first wave, a first-party module that holds the country's code. A pack is signed, versioned and effective-dated. Core never imports a country; the pack depends on the accounting, tax and e-invoicing modules, never the other way round. All of this is in section 1 of [docs/LOCALIZATION.md](https://github.com/SpaceCorps/obop/blob/main/docs/LOCALIZATION.md).

For Germany the plan names a module `l10n_de` and a data pack `l10n-de`, on top of a shared `l10n-eu` pack that holds the EN 16931 code lists and VAT checks. The first wave (W1) is the window from 2027-01 to 2027-09 in the [roadmap](/roadmap/). If you want the general idea of modules first, read [writing an obop module manifest](/blog/writing-an-obop-module-manifest/) and the [apps and modules concept page](/docs/concepts/apps-and-modules/).

<figure>
<img src="/blog/german-localisation-pack-datev-gobd-xrechnung/diagram-german-pack-layers.png" alt="Diagram, not a screenshot: three boxes for the core modules, the l10n-eu data pack and the l10n-de pack, listing the planned contents and the DATEV licence blocker." width="1200" height="630" style="max-width:100%;height:auto">
<figcaption>A diagram drawn for this post from LOCALIZATION.md. Nothing in it is released.</figcaption>
</figure>

## Why is Germany first?

The owner ruled that Germany comes first (D4, OR-7), and the dates follow the law. According to the localisation document, German businesses have had to be able to receive EN 16931 e-invoices since 2025-01-01. Issuing becomes compulsory from 2027-01-01 for businesses with more than EUR 800,000 turnover in the previous year, and for all businesses from 2028-01-01. The pack's stable target of 2027-09-30 was ratified by the owner (OR-13) and sits 93 days before the all-issuer date. The earlier post [E-invoicing for Germany and Sweden](/blog/e-invoicing-for-germany-and-sweden/) goes through the law in more detail, and the [BMF site](https://www.bundesfinanzministerium.de) is where the German finance ministry publishes its guidance. Check it before relying on any date: the document itself flags a draft bill from September 2026 as a watch item.

The stable date has a condition. A pack is stable only with green automated oracles, golden test cases and a recorded accountant sign-off. Without them it stays beta and the date does not move.

## What would the pack contain?

The W1 scope in the document lists:

- **Chart and taxes.** The SKR03 and SKR04 charts and German tax templates.
- **UStVA.** The advance VAT return, computed from tax tags. Transmission through [ELSTER](https://www.elster.de) is the user's step or a later adapter, never core.
- **EC sales list.**
- **DATEV export.** A file in DATEV's EXTF format, for the accountant who works in [DATEV](https://www.datev.de).
- **GoBD export.** An audit file for German bookkeeping rules.
- **E-invoices.** Issue and receive by email or file, in XRechnung and ZUGFeRD, built on EN 16931.
- **Bank import.** camt.053 and MT940 statements.

The exports are meant to be one hook family, `AuditFileExporter`, that reads the same ledger. The finance spec ([docs/spec/finance.md](https://github.com/SpaceCorps/obop/blob/main/docs/spec/finance.md)) gives the command: `audit_file.export`, with kinds `datev_extf` and `gobd` in W1. It is audited and needs the export operation. The localisation document adds that Odoo keeps these exports in paid modules, and that obop would generate them for free in the same install. That comparison comes from the document's own research; it is not something this site has tested.

## What is blocked?

The chart. SKR03 and SKR04 are published by DATEV, and the document says it found no licence terms. Odoo and ERPNext ship them, which "tolerates the practice but is not legal clearance". Because everything in the obop repository is AGPL-3.0-only and anyone may copy it, the plan is that no SKR account list enters the public repository until DATEV confirms in writing that redistribution is allowed. The fallback is a data pack that each licensee downloads. Until then, the free sample sandbox would use a non-DATEV sample chart or none. The same section says that DATEV and ELSTER test systems were not reachable, so those parts rest on golden cases and an accountant's sign-off, and a claim beyond what the checks cover is not to be made.

Another open point is DATEV Connect online, which depends on DATEV's own developer programme. The document says it is not placed in W1.

This is why the plan keeps the account list separate from the role mapping that taxes and postings use, so that a pack can publish its mappings and load a list the user supplies.

<figure>
<img src="/blog/german-localisation-pack-datev-gobd-xrechnung/roadmap-page.png" alt="Real screenshot of the obop roadmap page from a local build of this site, showing the waves and the statement of what is planned." width="1200" height="800" style="max-width:100%;height:auto">
<figcaption>Screenshot of the roadmap page from a local build of this site.</figcaption>
</figure>

## What exists today?

Very little of the German pack, and some of the pieces around it. The roadmap says the only bundled country package today is the experimental Accounting Sweden, and that nothing in it has been checked against the tax authority. No `l10n_de` module exists in the repository.

What does exist is the e-invoice reader. The crate [obop-edi](https://github.com/SpaceCorps/obop/tree/main/src/crates/kernel/obop-edi) reads an XRechnung, Peppol BIS Billing 3.0 or plain EN 16931 file, in the CII or UBL syntax, into one record. It only reads: it does not add up totals or apply the business rules, so that a wrong file can still be shown to the person who must reject it. It refuses DTDs and limits node counts, and accepts only UTF-8. The post [the e-invoice reader](/blog/e-invoice-reader-obop-edi/) walks through it. The pack's tests are planned against the KoSIT validator and Mustang, named in the document as the reference checkers: the [KoSIT validator](https://github.com/itplr-kosit/validator) and the [Mustang project](https://github.com/ZUGFeRD/mustangproject), with the standard itself on [xeinkauf.de](https://xeinkauf.de/xrechnung/) and the ZUGFeRD format at [ferd-net.de](https://www.ferd-net.de).

The Accounting app is a beta whose page says tax amounts are typed in by hand. Ledger rules that matter for the GoBD, such as posted entries that cannot be edited, are discussed in [books protected by the database](/blog/books-protected-by-the-database/), and the [Invoicing app](/apps/invoicing/) already gives gapless numbers ([invoicing and gapless numbers](/blog/invoicing-app-gapless-numbers/)).

<figure>
<img src="/blog/german-localisation-pack-datev-gobd-xrechnung/apps-accounting-page.png" alt="Real screenshot of the obop site built locally: the Accounting app page, showing maturity Beta, version 0.7.0 and the note that tax amounts are typed in by hand." width="1200" height="800" style="max-width:100%;height:auto">
<figcaption>Screenshot of the Accounting app page from a local build of this site.</figcaption>
</figure>

## How would I use it when it exists?

The planned commands are in the localisation document's CLI table, for example `obop tax_return compute` and `obop audit_file export`, and e-invoices are validated and sent with `obop e_document validate|send`. These are plans, and their exact form may change. Today you can only see how the generated command catalogue works:

```bash
obop --help
```

For a short, practical view of the German rules, this video shows how to receive and process e-invoices: [Receive & process e-invoices in Germany (ZUGFeRD & XRechnungen)](https://www.youtube.com/watch?v=9Wt2_DlEqug), by TAXFIT in Germany on YouTube. It is not an obop video and is not tax advice. The [e-invoicing mandate](https://github.com/SpaceCorps/obop/blob/main/docs/BUSINESS.md) is also part of the first customer journey in BUSINESS.md ("issue a compliant invoice and get paid").

obop gives no compliance warranty. Pack content is law-defined and provided as is.

## What to read next

- [E-invoicing for Germany and Sweden](/blog/e-invoicing-for-germany-and-sweden/): the law and the first design previews.
- [The e-invoice reader](/blog/e-invoice-reader-obop-edi/): what reads files today.
- [AGPL-3.0-only and no paid tier](/blog/obop-apache-2-licence-and-no-paid-tier/): why the pack is free and why DATEV's licence matters.
- [obop and Odoo](/blog/obop-and-odoo-clean-room-reimplementation/): where the Odoo comparison in this post comes from.
- The [Accounting app](/apps/accounting/) and the [FAQ](/docs/reference/faq/).
