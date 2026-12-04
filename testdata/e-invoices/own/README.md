# obop's own e-invoices: fictitious test data

Everything here is **invented**. Every file says `FAKE TEST DATA` in an XML comment.

- Company names end in "(TEST)", and email domains are `.example`.
- German VAT ids are `DE0000000xx`.
- The IBANs in 02 (`DE02100100100006820101`) and in 01 and 03 to 07 (`DE02120300000000202051`) are widely published example IBANs with valid check digits, not invented ones. Never pay to them.

Nothing here is a real business or a real invoice.

| File | Expect | What it tests |
|---|---|---|
| 01-valid-cii-one-line.xml | ok | XRechnung CII, one line, 19 % VAT |
| 02-valid-ubl-consulting.xml | ok | XRechnung UBL syntax |
| 03-valid-cii-two-vat-rates.xml | ok | 19 % and 7 %, two tax breakdowns |
| 04-valid-cii-credit-note.xml | ok | credit note (type 381) referring to RE-2026-4711 |
| 05-error-wrong-total.xml | error | grand total 1200.00 ≠ 1000.00 + 190.00 (BR-CO-15) |
| 06-error-no-due-date-no-terms.xml | error | amount due without due date or payment terms (BR-CO-25) |
| 07-duplicate-of-01.xml | duplicate | same seller VAT id and number as 01 |
| 08-not-an-einvoice.xml | error | valid XML, but not an invoice |
| 09-broken-xml.xml | error | cut-off file: the reader must fail cleanly |

`expected.json` says, per file, what a reader should return: number, dates, seller, buyer, lines, and net, VAT, gross and amount due **in minor units** (cents). The errors of 05 and 06 are rule checks and 07 is a duplicate: the reader reads all three, and a later step refuses them.

**What was checked.** Files 01 to 07 validate against the XML schemas: UBL 2.1 from OASIS for 02, and the CII D16B schema of the CEN artefacts 1.3.17 for the others. The amounts agree with `expected.json`, except in 05, which is wrong on purpose. **None of them has been run through the KoSIT validator.** That is singhabhiav-21/obop#7.

Written for obop by its contributors; Apache-2.0 like the rest of the repository.
