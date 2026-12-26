# E-invoice samples

Test data for reading EN 16931 e-invoices (XRechnung and Peppol BIS Billing 3.0). `provenance.json` names each set's authority, URL, licence, tag, commit and retrieval date, with a SHA-256 for every committed file (docs/LOCALIZATION.md 1.6). `crates/kernel/obop-edi/tests/samples.rs` checks it, and `crates/kernel/obop-edi/tests/read_official.rs` reads every official sample.

| Folder | Set | Licence | Committed? |
|---|---|---|---|
| `own/` | obop's own invoices, all **fictitious**: German XRechnung in CII and UBL, valid and broken (01 to 09, EUR), and Swedish Peppol BIS Billing 3.0 in UBL (10 to 12, SEK) | Apache-2.0 | yes |
| `kosit/` | KoSIT XRechnung testsuite `v2026-08-31`: 48 of the 72 business cases, the ones under 100 KB, in UBL (`*_ubl.xml`) and CII (`*_uncefact.xml`) | Apache-2.0 (`kosit/LICENSE`, attribution in `NOTICE`) | yes, unchanged copies |
| `target/e-invoice-samples/cen/` | CEN/TC 434 validation artefacts `validation-1.3.17`: 32 examples in UBL and CII | EUPL-1.2 (copyleft, not on the `deny.toml` allow-list) | no, fetched |
| `target/e-invoice-samples/peppol/` | OpenPeppol BIS Billing 3.0 `3.1.0`: 26 examples and snippets | unclear: no licence file, README note or header found at this tag, so this is a question for counsel | no, fetched |

ZUGFeRD / Factur-X samples (for example those of the Mustang project) are PDFs with the XML inside; they are chosen with #6, which takes the XML out of the PDF.

## What the official samples prove

Every official file is read, except three CEN CII examples that declare ZUGFeRD 1.0 COMFORT (`urn:ferd:CrossIndustryDocument:invoice:1p0:comfort`), which is not EN 16931; the test lists them with that reason. Each file that is read must keep the syntax of its set and satisfy BR-CO-10, BR-CO-13, BR-CO-15 and BR-CO-16 on the record the reader returns. For the XRechnung extension BR-DEX-09 takes the place of BR-CO-16: it adds the third-party payments (BT-DEX-002) to the amount due.

## The fetched sets

```sh
deploy/fetch-einvoice-samples.sh
```

The script downloads every file listed in `fetch.txt` from its pinned commit into `target/e-invoice-samples/` (or `$OBOP_EINVOICE_SAMPLES_DIR`), and keeps a file only when its SHA-256 matches. Locally, a test that needs these files skips and prints this command. CI runs the script and sets `OBOP_REQUIRE_EINVOICE_SAMPLES=1`, so there a missing file fails the test. A file with the wrong bytes always fails.

## Changing a set

- **New tag of a third-party set.** It must be past the pin cooldown (docs/DECISIONS.md D23). Update `tag`, `commit` and `retrieved` in `provenance.json`, and the lines of `fetch.txt` or the files under `kosit/` (with `NOTICE`), together with their hashes. The tests fail until they agree.
- **New own invoice.** Mark it `FAKE TEST DATA` in an XML comment, add its entry to `own/expected.json`, and list its hash in `provenance.json`.
- **Never commit** a file from `cen` or `peppol`, or any file whose licence is not Apache-2.0 or compatible with it (OR-1).
