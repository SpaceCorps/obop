---
title: "Reading e-invoices in Rust: the obop-edi crate for XRechnung and Peppol BIS"
description: "How obop-edi reads XRechnung, Peppol BIS Billing 3.0 and EN 16931 files in CII and UBL into one record, how it refuses hostile XML, and what it does not do yet."
date: "2026-12-17"
author: "obop"
---

The `obop-edi` crate reads an e-invoice, an XML file in the EN 16931 standard such as an XRechnung or a Peppol BIS Billing 3.0 invoice, into one Rust record. This post explains what the reader accepts, which business terms it keeps, how it treats hostile files and what it leaves to later steps. It is written from the crate's source code and test data. The crate is early: it is a library with its own tests, and no screen, CLI command or API route calls it yet.

## What does the obop-edi crate do?

It has one entry point, `obop_edi::read(bytes)`. You give it the bytes of an XML file and get back either an `EInvoice` or a `ReadError` that says what is wrong. The [crate's top-level documentation](https://github.com/SpaceCorps/obop/blob/main/src/crates/kernel/obop-edi/src/lib.rs) lists the supported inputs: XRechnung, Peppol BIS Billing 3.0 and plain EN 16931, in the UN/CEFACT CII D16B syntax and in the OASIS UBL 2.1 syntax, as an `Invoice` or a `CreditNote`.

This is the reading half of work the earlier post on [e-invoicing for Germany and Sweden](/blog/e-invoicing-for-germany-and-sweden/) describes as planned. Germany is the reason: structured e-invoices become compulsory between businesses in Germany in steps, and the [roadmap](/roadmap/) shows where the rest of the work stands. Reading comes first because a business must be able to receive e-invoices before it has to send them.

<figure style="margin:1.5rem 0">
<img src="/blog/e-invoice-reader-obop-edi/diagram-bytes-to-record.png" alt="Diagram, not a screenshot: XML bytes go into obop_edi::read, which chooses CII or UBL by the root element and fills one EInvoice record; totals, rule checks and duplicate checks are later steps outside the crate." width="1100" height="420" loading="lazy" style="max-width:100%;height:auto">
<figcaption>A diagram of what the reader does and where it stops, based on the crate source. It is not a screenshot.</figcaption>
</figure>

## How does it tell CII from UBL?

EN 16931 is the content of an invoice. CII and UBL are two XML syntaxes that can carry it; the [Peppol BIS Billing 3.0 documentation](https://docs.peppol.eu/poacc/billing/3.0/) and the [XRechnung pages of the German standards body](https://xeinkauf.de/xrechnung/) describe the national and network rules added on top. [UBL 2.1](https://docs.oasis-open.org/ubl/UBL-2.1.html) is an OASIS standard, and CII comes from [UN/CEFACT](https://en.wikipedia.org/wiki/UN/CEFACT).

The reader chooses the syntax from the namespace URI and the local name of the root element, never from the prefix. A file whose root is `CrossIndustryInvoice` in the CII namespace goes to the CII reader. A UBL `Invoice` or `CreditNote` goes to the UBL reader. Anything else that is well-formed XML returns `UnknownFormat`. The prefix does not matter, because a prefix is only a local nickname in XML.

## Which business terms does it keep?

The record is named after the standard. Each field in [model.rs](https://github.com/SpaceCorps/obop/blob/main/src/crates/kernel/obop-edi/src/model.rs) has a comment with its business term number, so that a field can be traced to the specification. A few examples:

- BT-1 invoice number, BT-2 issue date, BT-9 due date, BT-5 currency.
- BT-3 type code: 380 for an invoice, 381 for a credit note.
- BT-24 specification identifier, kept as written, plus a `Format` that names the standard and the syntax.
- BG-4 seller and BG-7 buyer, each with a name and a VAT identifier.
- BG-25 lines: identifier, item name, quantity, unit code, net price, line net amount, VAT category and rate.
- BG-23 VAT breakdown groups and BG-22 document totals, from the sum of lines to the amount due for payment.

Amounts, quantities and rates are exact decimals, held as written. A price of `25.00` keeps its two places, and nothing passes through a floating point number. That matters for money, and it matches the repository's rule on money paths in the [finance specification](https://github.com/SpaceCorps/obop/blob/main/docs/spec/finance.md). Currency codes follow [ISO 4217](https://en.wikipedia.org/wiki/ISO_4217). The reader accepts every lexical form of an XML decimal, as defined in [XML Schema datatypes](https://www.w3.org/TR/xmlschema-2/), including `5.` and `.5`.

Dates are real days. The CII form is `YYYYMMDD` (format 102), and the UBL form is `YYYY-MM-DD`. `2026-02-29` and `2026-11-31` are refused with the reason "no such day".

## Why does a reader need limits?

An invoice file comes from outside, so the reader treats it as hostile. The crate documentation lists its safeguards:

- A DTD is refused, so there is no entity expansion and nothing is fetched. This closes the door on the [billion laughs attack](https://en.wikipedia.org/wiki/Billion_laughs_attack).
- At most 1,000,000 XML nodes are parsed.
- An element may have at most 64 attributes, and at most 64 namespace declarations may be in scope.
- Elements may be nested at most 100 deep.
- Only UTF-8 is accepted, with an optional byte order mark. A file in ISO-8859-1 or UTF-16 is refused, whatever its XML declaration says.

The attribute, namespace and depth limits are counted in one pass before parsing, in [prescan.rs](https://github.com/SpaceCorps/obop/blob/main/src/crates/kernel/obop-edi/src/prescan.rs). The source comment gives the reason: the parser's running time grows with the square of an element's attributes, and its memory with the namespaces in scope. The parser itself is [roxmltree](https://github.com/RazrFalcon/roxmltree), a read-only XML tree reader (see its [documentation](https://docs.rs/roxmltree)). The crate sets `allow_dtd: false` when it parses.

There is no size limit. A file over 50 MB is still read, and a helper `size_warning` returns the sentence that a screen, the API or the CLI would show for it. The source notes that the largest real sample in the repository is 3.3 MB, with an attachment embedded as base64.

## What does it deliberately not do?

The reader only reads. It does not add up totals, apply the business rules of EN 16931 (the BR rules) or of XRechnung (the BR-DE rules), and it does not look for duplicates. Each is a separate step. The stated reason is practical: a file with a wrong total can still be read and shown to the person who must reject it.

The repository's own test data shows the split. `05-error-wrong-total.xml` has a grand total of 1200.00 where the parts give 1190.00, which breaks rule BR-CO-15. `06-error-no-due-date-no-terms.xml` breaks BR-CO-25. `07-duplicate-of-01.xml` repeats the seller and number of the first file. The [test data README](https://github.com/SpaceCorps/obop/blob/main/src/testdata/e-invoices/README.md) says the reader reads all three, and a later step refuses them. Pull requests for the first rule checks exist on GitHub, but they are not in the main branch at the time of writing, so this post does not describe them.

A few more limits are plain in the code. A credit note's preceding invoice (BT-25) keeps only the first reference, though the standard allows several. ZUGFeRD and Factur-X, which put the XML inside a PDF, are not read: the sample README says taking the XML out of the PDF is separate work. Writing an e-invoice is not in the crate either.

## How is it tested?

There are four test files under [crates/kernel/obop-edi/tests](https://github.com/SpaceCorps/obop/tree/main/src/crates/kernel/obop-edi/tests). One reads obop's own invoices. These are fictitious: every file says `FAKE TEST DATA`, the company names end in "(TEST)", and the IBANs are published example numbers. They include German XRechnung in CII and UBL, a credit note and three Swedish Peppol BIS files, one of them with reverse charge.

Another file, [read_official.rs](https://github.com/SpaceCorps/obop/blob/main/src/crates/kernel/obop-edi/tests/read_official.rs), reads the official samples. The README lists 48 of the 72 business cases of the [KoSIT XRechnung test suite](https://github.com/itplr-kosit/xrechnung-testsuite), the ones under 100 KB, committed unchanged with their Apache-2.0 licence. The samples of the European standards body and of OpenPeppol are fetched by a script and not committed, because of their licences. Each file that is read must keep its syntax and satisfy four arithmetic rules on the returned record. Three CEN examples that declare ZUGFeRD 1.0, which is not EN 16931, are listed with that reason.

A third test, `same_terms.rs`, takes a CII file and a UBL file with the same content and asserts that the two records are equal apart from the `format` field. That is the point of one record for both syntaxes.

<figure style="margin:1.5rem 0">
<img src="/blog/e-invoice-reader-obop-edi/blog-e-invoicing-post.png" alt="Screenshot of the earlier obop blog post on e-invoicing for Germany and Sweden, captured from a local build of the site." width="1100" height="800" loading="lazy" style="max-width:100%;height:auto">
<figcaption>The earlier post on e-invoicing, captured from a local build of the site. It sets out the plan that this crate is the first part of. A real page, not a design preview.</figcaption>
</figure>

## How do you try it?

The crate has a doc test that reads a sample and checks two values. You can run the whole suite from a clone of the repository:

```bash
git clone https://github.com/SpaceCorps/obop.git
cd obop/src
cargo test -p obop-edi
```

The doc test reads `01-valid-cii-one-line.xml` and asserts that the invoice number is `RE-2026-4711` and that the amount due is `1190.00`. Tests that need the fetched official samples skip and print the fetch command when the files are missing. To watch the format difference, open sample 01 (CII) and sample 02 (UBL) side by side: the tags differ, and the record is the same.

For an overview of how the formats fit together, see the video [XRechnung, ZUGFeRD, Factur X and Peppol Explained](https://www.youtube.com/watch?v=7MY9PhL6zV0) from the Supedio | PEDIF channel. It is about the formats in general and not about obop.

<figure style="margin:1.5rem 0">
<img src="/blog/e-invoice-reader-obop-edi/roadmap-page.png" alt="Screenshot of the obop roadmap page, captured from a local build of the site." width="1100" height="800" loading="lazy" style="max-width:100%;height:auto">
<figcaption>The roadmap page, captured from a local build of the site. A real page, not a design preview.</figcaption>
</figure>

## What to read next

The [finance specification](https://github.com/SpaceCorps/obop/blob/main/docs/spec/finance.md) describes the planned e-invoice flow: receiving a file into a draft bill, and issuing one from a posted invoice. Much of it is marked as proposed, so treat it as a plan. The [localization document](https://github.com/SpaceCorps/obop/blob/main/docs/LOCALIZATION.md) explains the rule packs. To see what exists on the invoicing side today, read [obop Invoicing: draft, post and a gapless yearly invoice number](/blog/invoicing-app-gapless-numbers/), and for how an agent's request to post is approved, [how agents propose and people approve](/blog/how-obop-agents-propose-and-people-approve/). The source is on [GitHub](https://github.com/SpaceCorps/obop).
