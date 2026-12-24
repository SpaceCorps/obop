---
title: "E-invoice validation in obop: which EN 16931 rules are checked"
description: "obop-edi checks four EN 16931 business rules on an invoice it has read. See the rules, real output on sample files and what is not validated yet."
date: "2026-12-24"
author: "obop"
---

E-invoice validation means checking an electronic invoice against the business rules of EN 16931, the European standard. obop's `obop-edi` library now checks four of those rules. This post shows which ones, what the output looks like and how much is still missing, so you do not mistake it for a full validator.

The short version: it is a Rust library. No obop app, screen or command calls it yet.

## What happens before validation?

First the file is read. `read` takes the bytes of an XML file in the UN/CEFACT CII or OASIS [UBL 2.1](https://docs.oasis-open.org/ubl/UBL-2.1.html) syntax and returns one record with the number, parties, lines, VAT breakdown and totals. We covered that in [reading e-invoices with obop-edi](/blog/e-invoice-reader-obop-edi/).

Reading and validating are separate on purpose. The [library header](https://github.com/SpaceCorps/obop/blob/main/src/crates/kernel/obop-edi/src/lib.rs) says a file with a wrong total must still be readable, so it can be shown to the person who has to reject it. Then `validate` lists every broken rule at once, not only the first.

<figure>
<img src="/blog/e-invoice-validation-en-16931-obop/diagram-read-then-validate.png" alt="Diagram, not a screenshot: an XML file goes to read, which gives a record, then to validate, which gives findings marked fatal or warning." width="1200" height="630" style="max-width:100%;height:auto">
<figcaption>Diagram of the two separate steps.</figcaption>
</figure>

## Which EN 16931 rules does obop check?

Four, in [validate.rs](https://github.com/SpaceCorps/obop/blob/main/src/crates/kernel/obop-edi/src/validate.rs):

- **BR-CO-10:** the sum of line net amounts equals the line amounts added up.
- **BR-CO-13:** the total without VAT equals the line total minus document allowances plus document charges.
- **BR-CO-15:** the total with VAT equals the total without VAT plus the total VAT.
- **BR-CO-25:** when an amount is due, there is a due date or payment terms.

The first three are fatal, which means the invoice is refused. BR-CO-25 is a warning. It is in the text of the standard, but the code notes that the European committee removed it from its [validation artefacts](https://github.com/ConnectingEurope/eInvoicing-EN16931) in April 2026, and one of the committee's example credit notes breaks it. obop shows it and does not refuse.

<figure>
<img src="/blog/e-invoice-validation-en-16931-obop/diagram-four-rules.png" alt="Diagram, not a screenshot: the four rules BR-CO-10, 13, 15 and 25 with their business terms and severity." width="1200" height="630" style="max-width:100%;height:auto">
<figcaption>Diagram of the rules that are checked.</figcaption>
</figure>

## What does a finding look like?

Each finding carries the rule id, a severity, a message in English with the numbers, the business terms involved and, for a comparison, the given and computed amounts. A screen could use those to highlight the wrong field.

The call is short:

```rust
let invoice = obop_edi::read(&xml)?;
for finding in obop_edi::validate(&invoice) {
    println!("[{:?}] {finding}", finding.severity);
}
```

We ran it on five of the repository's fictitious sample files. This is the output:

<figure>
<img src="/blog/e-invoice-validation-en-16931-obop/validator-output.png" alt="Rendering of real program output: a valid file with no findings, a wrong total flagged BR-CO-15, a missing due date warning and two files not read." width="1200" height="630" style="max-width:100%;height:auto">
<figcaption>Real text output, drawn as a picture. It is not a screen of the app.</figcaption>
</figure>

The valid file has no findings. The file with a grand total of 1200.00, where net and VAT give 1190.00, breaks BR-CO-15. The file without a due date or terms gets a warning. The last two are not validated at all, because they cannot be read: one is not an invoice and one is broken XML.

## How are rounding and huge numbers handled?

A rule that compares a given amount with a sum rounds the sum to two decimals first and leaves the given amount as written. The code follows the committee's artefacts, where a tie rounds toward positive infinity.

Amounts are exact decimals. If a number is too large or too precise to compute with, the rule is reported as a fatal finding that says so. A rule is never silently skipped, because that would let a wrong invoice pass.

## Where does obop differ from the official artefacts?

The source names two cases for BR-CO-15. The official UBL rule needs exactly one VAT total in the invoice currency, so it refuses an invoice without one; obop lets it pass. The official CII rule also accepts a total with VAT equal to the total without VAT, whatever the VAT total says; obop refuses that when VAT is not zero.

BR-CO-13 is a little more lenient than the official rule when the line total has more than two decimals. These are reasons not to treat a clean result as proof of conformity.

## What protects the reader from hostile files?

An invoice usually comes from outside your company, so reading it has limits before any rule runs. A document type declaration is refused, so there is no entity expansion and nothing is fetched. Only UTF-8 is accepted. A file may have at most one million XML nodes. An element may have at most 64 attributes and 64 namespace declarations in scope, and elements may be nested at most 100 deep. These counts are made in one pass before parsing, because the parser would otherwise take very long on some crafted files.

There is no size limit that refuses a file. Above 50 MB the library produces a warning, since a real e-invoice is rarely that large. Values of more than 38 digits are refused rather than rounded.

## What do the official samples prove?

The repository has a test that reads the official German and European samples. According to the [test data README](https://github.com/SpaceCorps/obop/blob/main/src/testdata/e-invoices/README.md), every file is read except three European examples that declare the older ZUGFeRD 1.0 COMFORT profile, which is not EN 16931. The files that are read must satisfy the totals rules on the record the reader returns. That shows the reader keeps the amounts right on those files. It does not show that obop accepts only valid invoices.

## What is not validated yet?

A lot. The module header says rules that need the XML itself, such as schema and code lists, and the duplicate check are separate steps. In the main branch today:

- There is no XSD schema check and no code list check.
- There are no German XRechnung rules (the BR-DE set) and no Peppol rules.
- BR-CO-16, the amount due, is not part of `validate`. A [pull request for it](https://github.com/SpaceCorps/obop/pull/346) was open on 24 December 2026.
- Duplicate invoices are not detected. The sample `07-duplicate-of-01.xml` is valid on its own.
- There is no screen or command, so nothing blocks a posting or a receipt.

The [finance specification](https://github.com/SpaceCorps/obop/blob/main/docs/spec/finance.md) plans a Rust rule engine driven by rule sets derived from the pinned European and German artefacts, with the Java validator used only in CI. That is a plan, not the current code. For official context, see [XRechnung](https://xeinkauf.de/xrechnung/) and [Peppol BIS Billing 3.0](https://docs.peppol.eu/poacc/billing/3.0/). Until the engine exists, run a full validator on invoices that matter.

A video that explains rule ids and how to decode validation errors, in the Peppol setting, is [Module 6: E-Invoice Validation Rules Explained by Knowledge Cafe](https://www.youtube.com/watch?v=a__pyzROmn0).

## How do you try it?

Clone the [repository](https://github.com/SpaceCorps/obop) and run the crate's tests from the `src` folder:

```bash
cargo test -p obop-edi
```

The sample files are in [testdata/e-invoices](https://github.com/SpaceCorps/obop/blob/main/src/testdata/e-invoices/README.md). obop's own samples are fictitious. The official European and Peppol sets are not committed for licence reasons and are fetched by a script; tests that need them skip when they are missing.

## What to read next

- [Reading XRechnung and Peppol files with obop-edi](/blog/e-invoice-reader-obop-edi/)
- [E-invoicing for Germany and Sweden](/blog/e-invoicing-for-germany-and-sweden/)
- [The German localisation pack](/blog/german-localisation-pack-datev-gobd-xrechnung/)
- [Invoicing with gapless numbers](/blog/invoicing-app-gapless-numbers/)
- The [roadmap](/roadmap/) and [apps and modules](/docs/concepts/apps-and-modules/)
