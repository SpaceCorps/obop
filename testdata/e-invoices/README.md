# E-invoice samples

Test data for reading EN 16931 e-invoices (XRechnung and Peppol BIS Billing 3.0). `provenance.json` names each set's authority, URL, licence and retrieval date, with a SHA-256 for every committed file (docs/LOCALIZATION.md 1.6). `crates/kernel/obop-edi/tests/samples.rs` checks it.

| Folder | Set | Licence | Committed? |
|---|---|---|---|
| `own/` | obop's own invoices, all **fictitious**: German XRechnung in CII and UBL, valid and broken (01 to 09, EUR), and Swedish Peppol BIS Billing 3.0 in UBL (10 to 12, SEK) | Apache-2.0 | yes |

## Changing a set

- **New own invoice.** Mark it `FAKE TEST DATA` in an XML comment, add its entry to `own/expected.json`, and list its hash in `provenance.json`.
- **Never commit** a file whose licence is not Apache-2.0 or compatible with it (OR-1).
