# obop's own e-invoices: fictitious test data

Everything here is **invented**. Every file says `FAKE TEST DATA` in an XML comment.

- Company names end in "(TEST)", and email domains are `.example`.
- German VAT ids are `DE0000000xx`.
- Swedish organisation numbers are `5500000012` and `5500000020`, and their VAT ids are `SE` + the number + `01`. They are invented. Places 3–4 are `00`, and an organisation number's third digit is always at least 2: "Den tredje siffran är alltid lägst en tvåa för att undvika förväxling med personnummer" ([Skatteverket SKV 709, "Organisationsnummer", utgåva 8](https://docs.swedenconnect.se/technical-framework/mirror/skv/skv709-8.pdf), mirror, retrieved 2026-12-09). So neither can be a real organisation number. Their last digit is a valid Luhn check digit, because Peppol BIS requires one (SE-R-013, PEPPOL-COMMON-R049).
- 10 to 12 name no bank account (no bankgiro, plusgiro or IBAN), only payment terms.
- The IBANs in 02 (`DE02100100100006820101`) and in 01 and 03 to 07 (`DE02120300000000202051`) are widely published example IBANs with valid check digits, not invented ones. Never pay to them.

Nothing here is a real business or a real invoice.

| File | Expect | What it tests |
|---|---|---|
| 01-valid-cii-one-line.xml | ok | XRechnung CII, one line, 19 % VAT |
| 02-valid-ubl-consulting.xml | ok | XRechnung UBL syntax |
| 03-valid-cii-two-vat-rates.xml | ok | 19 % and 7 %, two tax breakdowns |
| 04-valid-cii-credit-note.xml | ok | credit note (type 381) referring to RE-2026-4711 |
| 05-error-wrong-total.xml | error | grand total 1200.00 ≠ 1000.00 + 190.00 (BR-CO-15) |
| 06-error-no-due-date-no-terms.xml | ok, with a warning | amount due without due date or payment terms (BR-CO-25); a warning because CEN removed BR-CO-25 from its validator in 1.3.17 |
| 07-duplicate-of-01.xml | duplicate | same seller VAT id and number as 01 |
| 08-not-an-einvoice.xml | error | valid XML, but not an invoice |
| 09-broken-xml.xml | error | cut-off file: the reader must fail cleanly |
| 10-valid-ubl-se-invoice.xml | ok | Peppol BIS 3.0 UBL, SEK, Swedish seller and buyer, F-skatt, 25 %, 12 % and 6 % |
| 11-valid-ubl-se-credit-note.xml | ok | Peppol BIS 3.0 UBL `CreditNote` (type 381) referring to F-2026-1001, no due date |
| 12-valid-ubl-se-reverse-charge.xml | ok | Swedish seller, German buyer: reverse charge (category AE, 0 %), `VATEX-EU-AE` and reason text |

`expected.json` says, per file, what a reader should return: number, dates, seller, buyer, lines, and net, VAT, gross and amount due **in minor units** (cents for EUR, öre for SEK; both have two decimal places). 05 breaks a rule (BR-CO-15), 06 gets a warning (BR-CO-25) and 07 is a duplicate: the reader reads all three; validation refuses 05, warns about 06, and the duplicate check will refuse 07.

## The Swedish samples and the rules they follow

Each rule below was read in the Peppol BIS Billing 3.1.0 rule files: [`PEPPOL-EN16931-UBL.sch`](https://github.com/OpenPEPPOL/peppol-bis-invoice-3/blob/35f81dfd97a01043af84e4c546686fd6ff824877/rules/sch/PEPPOL-EN16931-UBL.sch) and [`CEN-EN16931-UBL.sch`](https://github.com/OpenPEPPOL/peppol-bis-invoice-3/blob/35f81dfd97a01043af84e4c546686fd6ff824877/rules/sch/CEN-EN16931-UBL.sch), tag `3.1.0`, commit `35f81dfd`, retrieved 2026-12-12. The rule list is published at [docs.peppol.eu/poacc/billing/3.0/rules/ubl-peppol/](https://docs.peppol.eu/poacc/billing/3.0/rules/ubl-peppol/).

| Rule | What the samples do |
|---|---|
| PEPPOL-EN16931-R004 | `CustomizationID` is `urn:cen.eu:en16931:2017#compliant#urn:fdc:peppol.eu:2017:poacc:billing:3.0` |
| PEPPOL-EN16931-R001, R007 | `ProfileID` is `urn:fdc:peppol.eu:2017:poacc:billing:01:1.0` |
| PEPPOL-EN16931-R003 | a buyer reference is given |
| PEPPOL-EN16931-R010, R020 | buyer and seller have an `EndpointID`: scheme `0007` (Swedish organisation number) for Swedish parties, `9930` (German VAT id) for the German buyer of 12 |
| PEPPOL-COMMON-R049 | a scheme `0007` identifier has 10 digits and a valid Luhn check digit |
| SE-R-001, SE-R-002 | the Swedish seller's VAT id has 14 characters, the last 12 numeric |
| SE-R-003, SE-R-004, SE-R-013 | the seller's organisation number (`PartyLegalEntity/CompanyID`) is numeric, has 10 digits and a valid Luhn check digit |
| SE-R-005 | the seller's other `PartyTaxScheme` (not `VAT`) says `Godkänd för F-skatt` |
| SE-R-006 | category `S` uses only 25, 12 or 6 %; since 3.1.0 the rule applies only when the buyer is Swedish too (10 and 11; 12 has a German buyer) |
| BR-AE-02 | 12 has the seller's and the buyer's VAT ids |
| BR-AE-05, BR-AE-08, BR-AE-09 | 12: the AE line has rate 0, the AE taxable amount is the line total, the AE tax amount is 0 |
| BR-AE-10, BR-CL-22, PEPPOL-EN16931-P0107 | 12: the AE breakdown has the code `VATEX-EU-AE` (from the VATEX list, only with category AE) and the text "Omvänd betalningsskyldighet" (Swedish for reverse charge) |
| BR-55, UBL-SR-07 | 11 names the invoice it credits in `BillingReference/InvoiceDocumentReference/cbc:ID` |

The VAT rate of each line in 10 follows Skatteverket's page ["Momssatser och undantag från moms"](https://www.skatteverket.se/foretag/moms/saljavarorochtjanster/momssatserochundantagfranmoms.4.58d555751259e4d66168000409.html) (retrieved 2026-12-09):

| Line | Rate | Skatteverket |
|---|---|---|
| consulting hours | 25 % | "Det är 25 procent moms på nästan alla varor och tjänster" |
| conference lunch served on site (catering) | 12 % | "Du ska ta ut 12 procent vid försäljning av restaurangtjänster och cateringtjänster." Since 1 April 2026 food is 6 % ("Från och med 1 april 2026 ska du ta ut 6 procent moms på försäljning av livsmedel."), but restaurant and catering services stay at 12 % |
| reference book | 6 % | books are listed at 6 % ("böcker, broschyrer, häften och liknande alster") |

**What was checked.** Files 01 to 07 validate against the XML schemas: UBL 2.1 from OASIS for 02, and the CII D16B schema of the CEN artefacts 1.3.17 for the others. The amounts agree with `expected.json`, except in 05, which is wrong on purpose. **None of them has been run through the KoSIT validator.** That is singhabhiav-21/obop#7.

Files 10 to 12 validate against the OASIS UBL 2.1 schemas (`UBL-Invoice-2.1.xsd`, `UBL-CreditNote-2.1.xsd`) and pass both Peppol BIS Billing 3.1.0 rule files above with no failed assertion, fatal or warning. They were run on 2026-12-12: the schemas with xmllint (libxml2 2.13.1), the rule files with Saxon-HE 12.7 and SchXslt 1.10.1. The tools ran locally and are not part of the repository or of CI. A copy of 10 with a wrong Luhn digit, a 13 % rate and no F-skatt text failed SE-R-005, SE-R-006, SE-R-013, PEPPOL-COMMON-R049, BR-S-09 and BR-CO-17, which shows the run can fail. They have not been through a Peppol access point.

Written for obop by its contributors; these test invoices retain their Apache-2.0 licence.
