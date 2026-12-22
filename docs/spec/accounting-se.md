# Accounting Sweden: moving open-accounting-sweden into obop

- **Status:** Draft 0.1. PROPOSED. No owner ruling covers this area yet.
- **Date:** 2026-11-03
- **Scope:** How the domain model of open-accounting-sweden (OAS, our own project, MIT) maps onto obop, in stages: the `accounting_se` package, SIE 4 files, an importer for OAS data, and the later pieces (invoices, payroll, receipts, time).
- **Not verified:** Nothing in this document or in the package has been checked against Skatteverket (form SKV 4700, the AGI specification, any rate or deadline) or against the official SIE specification. Every box, code, rate and file layout named here comes from OAS, which itself marked them UNVERIFIED, or from general knowledge. An owner must check each one before any of it is relied on for a real return.

**Reading notes.** Decisions are cited by ID ([DECISIONS.md](../DECISIONS.md)). The package format is described in [MODULES.md](../MODULES.md). The ledger package this builds on is `packages/accounting.toml`. OAS is the repository `SpaceCorps/open-accounting-sweden`; "OAS" in this document means its server crates, `oas-server` (`vat.rs`, `ledger.rs`, `invoices.rs`, `payroll.rs`, `inbox.rs`) and its SQLite schema.

## 1. Purpose and scope

OAS is a small, self-hosted bookkeeping server for Swedish aktiebolag. obop has a general ledger package (`accounting`) and no Swedish rules. The plan is to carry the Swedish parts over as data models and importers on top of obop, not to port OAS code: obop's own commands, permissions, approvals and surfaces replace the OAS server, and OAS stays what it is.

Two rules shape every stage.

1. **No BAS chart in the public tree.** The BAS chart of accounts (kontoplan) and its account names are proprietary. Decision D34 and the provenance check in CI reject restricted data in the public tree. The package therefore contains no account number or account name list. Where a VAT code needs an account, the field is a reference the user fills from their own chart. A later step takes a BAS file that the licensee supplies (section 8).
2. **Everything starts unverified.** OAS marks every VAT box mapping UNVERIFIED until the owner checks it. The package keeps that: each box and each code has a `review` state that starts at `unverified`, and only the stricter `accounting.approver` group can move it.

## 2. Status of each stage

| Stage | What it is | Status |
|---|---|---|
| 1. Ledger | Accounts, journals, entries, periods, fiscal years, gapless numbering, approval to post | Built (`packages/accounting.toml`), plus the Swedish company and voucher series models of this PR |
| 2. VAT | VAT boxes, VAT codes, the VAT report per period with propose and approve | `packages/accounting_se.toml` (bundled in the catalogue; labels in de, fr, pl, fi, sv and es are machine-drafted); the boxes are computed from the ledger by `vat_computation.compute` (section 3.2); UNVERIFIED, never compared with Skatteverket or run on PostgreSQL |
| 3. SIE 4 | Import and export of SIE 4 files | Built: the crate `obop-sie` (file format) and the commands `obop sie export|import` and `sie_exchange.export|import` (section 4.1); tested on generated files only, NOT checked against the official SIE specification, never run against Fortnox, Visma or a real file |
| 4. OAS importer | `obop import oas` reads the OAS SQLite file and documents directory | Built for company, accounts, vouchers with entries, customers, receipts, projects, tracked time, issued invoices and credit notes (`crates/modules/obop-import-oas/src/`, sections 5.3 and 5.4); payroll, bank lines and unapproved drafts are listed as skipped; the tests use generated data only |
| 5. Invoices | Customer invoices with the ledger voucher | First slice: `invoice_posting.create_move` books a posted invoice as a draft move (section 6); UNVERIFIED against Swedish invoice and VAT rules; `invoice_credit.create` credits a booked invoice with a draft credit invoice and a draft reversing move (section 6.2); EU and export cases, posting a credit invoice, payment matching not built |
| 6. Payroll and AGI | Employees, pay runs, employer contributions, AGI file | Data model only, in `packages/contrib/payroll_se/payroll_se.toml` ([payroll-se.md](payroll-se.md); installable by upload, not bundled; every rate and rule UNVERIFIED, nothing seeded); no computation, no AGI XML |
| 7. Receipts and bank | Receipt archive, bank lines, matching | First slice: `bank_matching.suggest` and `bank_matching.book` (section 7.1) match a bank line to a posted invoice by exact amount and book it as a draft move; UNVERIFIED; receipts matching, scoring, Swedish bank file import and reconciliation not built |
| 8. Time tracking | Projects, time entries, billing | First slice built: `time_billing.create_invoice` bills approved time as a draft `invoice` (section 7.2); a project's customer and hourly rate (projects 0.6.0), lines per task and the Bill time button on a project are built; payroll-style extras and VAT are not |
| 9. Immutability and hash chain | Vouchers that cannot change, with a verifiable chain | Not built; waits on K5 (see 9) |

## 3. Stage 1 and 2: the `accounting_se` package

The package `accounting_se` depends on `accounting` (`^0.3`) and needs core 0.2.1 (it uses field limits, D90). It is declarative (X1) and ships no rows.

| Model | Holds | OAS source |
|---|---|---|
| `accounting_se_company` | Name, organisation number, VAT number, F-tax, fiscal year start month, VAT period (monthly, quarterly, yearly), currency, address, contact | table `company` |
| `accounting_se_voucher_series` | Series code (one to three letters, `A` in OAS), name, journal, default flag | column `voucher.series` |
| `accounting_se_vat_box` | Box number, title, kind (base, output, input, result), not-used flag, review state | table `vat_box` |
| `accounting_se_vat_code` | Code, treatment, rate in basis points, base box and side, VAT box, VAT account, VAT side, tax, review state | tables `vat_code` and `vat_account` |
| `accounting_se_vat_report` | One period: dates, due date, computed output VAT, input VAT and VAT to pay, the confirmation flag, state | the report built in `vat.rs` |
| `accounting_se_vat_report_line` | One box of a report with its amount and the voucher references behind it | the `boxes` array of the OAS report |

**Review state.** `review` is a select (`unverified`, `verified`) that the actions `verify` and `unverify` move; both need `accounting.approver` and a human approval, so an agent can only propose them. `verified` is a computed bool on the same record. Nothing in the package is created as verified.

**Report states.** `draft`, `proposed`, `approved`, `filed`. `propose` can be run by anyone with `accounting.user`, agents included. `approve` and `record_filed` need `accounting.approver` and an approval. `approve` is refused unless `boxes_confirmed` is true, the approver's statement that every box was compared with SKV 4700 and the mappings used are verified. `record_filed` only records that the return was filed somewhere else; nothing is sent to Skatteverket from obop.

**Amounts.** Money fields in minor units (öre). Rates in basis points (2500 is 25.00 percent). No floats. Output VAT, input VAT and VAT to pay on the report are computed from the lines (`sum(lines.amount where kind == "output")`), and VAT to pay is output minus input.

**Starter data (UNVERIFIED).** The package has no seed mechanism, so the rows below are a list to enter or import, taken from OAS and not checked against SKV 4700:

- Boxes: 05 (base), 10, 11, 12 (output VAT at 25, 12 and 6 percent), 21 and 22 (base, reverse-charge purchases of services from the EU and from outside it), 30, 31, 32 (output VAT on reverse charge at 25, 12 and 6 percent), 39 (base, sale of services to another EU country), 48 (input VAT), 49 (result).
- Codes: S25, S12, S6 (sale in Sweden), RCEU and RCNONEU (reverse-charge purchase), SEUSVC (sale of services to the EU), I25 (domestic purchase with input VAT), NONE. The treatment list also names export and exempt; OAS has no code for them yet.
- Which account feeds which box is not listed here on purpose (rule 1 of section 1).

**What X1 cannot express.** These are stated limits, not gaps in effort.

- **No derivation from the ledger.** A report cannot sum the ledger lines that carry a VAT code, because X1 has no joins, no aggregate over another model and no function that fills a record from several others. The preparer (a person, an agent or a later importer or X2 command) writes the report lines. OAS computes the boxes in SQL; that part is not ported.
- **No seeding.** A package cannot ship rows, so boxes and codes are entered or imported after install.
- **No VAT code on a ledger line.** A package cannot add a field to `accounting_move_line`, so a line cannot carry a `vat_code` the way an OAS entry does. The existing `tax_id` on the line stays the link; the mapping from code to tax is the optional `tax_id` of the code. Changing this needs a field in `accounting` itself (not done here).
- **Voucher series do not number.** The number of an entry is the gapless `JE/{year}/{seq}` series of `accounting`. A series record names a letter and a journal but cannot change the number format or keep its own counter. OAS numbers `A1`, `A2`, and so on; an import keeps the old number as a reference (section 5), not as the entry number.
- **Rows are not locked.** A report line or a box can be edited by anyone with the write group after a report is approved, because X1 does not lock records (MODULES.md section 10). The approve action stamps the state only.
- **Due date.** The date is entered. OAS computes it from the quarter and moves it off weekends; the rule has not been checked, so it is not copied.
- **Readiness checks.** OAS reports checks (unverified boxes, an amount in a box marked not used, reverse-charge consistency, vouchers without a code or receipt). `approve` has one assertion only (`boxes_confirmed`). The rest would need a command, not a model.

### 3.2 Computing a VAT report from the ledger (`vat_computation.compute`)

A typed command (REST, MCP, same functions as in `crates/modules/obop-finance/src/vat.rs`; group `accounting.user`) with input `report` (id or name) and `dry_run`. It reads the user's own `accounting_se_vat_box` and `accounting_se_vat_code` rows and the posted ledger; no box, code, rate or account is built in (D34), and nothing is checked against Skatteverket.

- Moves in state `posted` or `reversed` dated from `start_on` to `end_on` count; drafts and cancelled moves do not.
- A code maps a ledger line to a box through the `tax_id` it shares with the line: a line with that tax on any account but the code's VAT account adds to `base_box_id`; a line on `vat_account_id` adds to `vat_box_id`. A line on a VAT account without a tax is given to the one code whose tax is on another line of the same move; otherwise the run is refused and names the voucher. Each side is `credit - debit` or `debit - credit` as `base_side` and `vat_side` say. Amounts are integer ore, with overflow checks.
- It writes one `accounting_se_vat_report_line` per box any code points to (zero amounts included): kind copied from the box, amount, and the numbers of the vouchers behind it, one per line. The report totals (`output_vat`, `input_vat`, `vat_to_pay`) are the report's own computed fields over those lines. Result boxes get no line.
- It runs only on a report in state `draft`, replaces that report's lines, and clears `boxes_confirmed`. The report stays a draft; proposing and approving stay the person's, and `approve` still needs the approver's confirmation. An approved, proposed or filed report is refused.
- Refused in words: no code maps to a box, a code that maps to a box without `tax_id`, side or VAT account, two codes on one tax, a box that does not exist, an amount in a box marked `not_used`, an unattributable VAT line.
- `dry_run` computes and returns the lines and writes nothing. An agent may only dry-run; a real run needs a person. A run is not atomic across the delete and the create (a failure leaves the draft without lines; run it again).
- Tests: `crates/obop/tests/workflows/vat_tests.rs` (invented chart on memory storage only). Parity gap: no CLI verb and no UI button (docs/ISSUES.md K59).

## 4. Stage 3: SIE 4 (crate `obop-sie`)

The crate reads and writes SIE 4 files (the Swedish accounting exchange format) for the `accounting` models. OAS already exports SIE 4 from `ledger.rs`.

- The export is a function of posted entries, accounts, fiscal years and the company record. It needs the account names, which come from the user's own chart.
- The import is the other half of the BAS problem: a SIE file carries account names that come from the sender's chart. Importing creates the accounts of that file in the user's database. Whether the public repository may hold a fixture file with BAS names is a D34 question, so fixtures use invented numbers and names.
- Status of correctness: the file layout used by OAS and by the crate has **not** been compared with the official SIE specification. Interoperability with Fortnox, Visma or a real auditor's tool is untested.

### 4.1 The commands (built)

`obop sie export --year YYYY [--out FILE] [--db URL] [--token T]`
- Builds a `SieFile` of the posted moves (states `posted` and `reversed`; a reversed move was posted and its opposite move is an ordinary posted one) whose date is in the year: the `accounting_fiscal_year` that starts in YYYY, else the calendar year. Writes CP437 bytes with CRLF to `--out` (default `YYYY.se`) and prints counts and the SHA-256. Needs `accounting.user`.
- Company name and organisation number come from `accounting_se_company` when that package is installed (the organisation number of a sole trader is a personal identity number, so the file holds personal data); otherwise the file says `Unnamed company`. `#KTYP` comes from the account type (asset, liability and equity, income, expense). `#IB` of the balance sheet accounts is the sum of the posted moves before the year; `#UB` and `#RES` are derived by `obop-sie`. Accounts with a non-numeric code are left out, and an exported line on one is an error.
- Voucher series and number: the `reference` if it looks like `A17` (letters, then digits without a leading zero), so an imported file round-trips; else the journal code and the digits at the end of the move number; else the next free number of the journal's series. A pair is never used twice.

`obop sie import FILE [--dry-run] [--post] [--default-account-types | --account-types FILE] [--db URL] [--token T]`
- Parses the file (an unbalanced voucher, a duplicate series and number, or a voucher on an account without `#KONTO` is refused before anything is written). New accounts (matched by code) need a confirmed type, as for the OAS importer, with the same table (`import_oas::types`, UNVERIFIED defaults by class; a file without `#KTYP` is typed from the class of the number). One journal per series (an existing journal with that code is used). Each voucher is a draft `accounting_move` with series and number in `reference` (`A17`), the text and `#VER` dates in `narration`, and its lines.
- Idempotent through the import map: accounts and moves are created with `bulk_create` and a `source` key (system `sie:<hash of company name and organisation number>`, table `voucher`, id `<year start>:<series>:<number>`), so a re-run creates nothing; a move without lines (an interrupted run) gets them. A move with the same reference in the same journal that is not in the map is refused.
- `--post` runs the real `accounting_move.post`, one voucher at a time in file order, as the signed-in person (needs `accounting.approver`; an agent or a scoped token is refused). JE numbers follow the file order and carry the year of the posting.
- After a real run the debit and credit totals per account of the imported moves, the line count and (with `--post`) the posted state are compared with the file; a difference fails the run with exit 1.
- Not imported and always listed: `#IB` opening balances (no opening entry model), `#UB`/`#RES` (derived), object tags (`#DIM`/`#OBJEKT`), other years, `#SRU`, `#VALUTA`, `#KSUMMA`. The bulk rate limit (`OBOP_BULK_PER_MINUTE`, 12 calls a minute) is waited out by the CLI, 1000 rows per call.

The typed commands `sie_exchange.export` (input `year`) and `sie_exchange.import` (input `content_base64`, `dry_run`, `default_account_types`, `account_types`) carry the file as base64 and run the same functions for REST and MCP callers as themselves. They have no `--post`, and an agent may only dry-run the import (see cli.md). Tests: `crates/obop/tests/workflows/sie_tests.rs` (generated files only: round trip into a fresh database with an equal trial balance, dry run writes nothing, unbalanced file refused, re-run creates nothing).

## 5. Stage 4: the OAS importer (`obop import oas`)

An operator command: `obop import oas --from FILE.sqlite --documents DIR` (the first draft of this section said `--db`; `--db` is the obop database, as for every command). It reads the OAS SQLite file and the documents directory and writes obop records through the commands. It is CLI-only until the owner approves otherwise (the exemption list in the project instructions).

### 5.1 Table mapping

| OAS table | obop model | Notes |
|---|---|---|
| `company` | `accounting_se_company` | One row. `f_skatt` maps directly. `payment_info` and `contact_*` fold into the address and contact fields or are dropped (list them in the dry run). |
| `account` | `accounting_account` | `number` becomes `code`. OAS `kind` T, S, K, I (tillgång, skuld, kostnad, intäkt; the letters as OAS stores them) maps to `account_type`, and the mapping is lossy, because `accounting` has twelve types and OAS has four. The importer needs a mapping table the user confirms. The names are the user's own and are copied as they are. |
| `voucher` and `entry` | `accounting_move` and `accounting_move_line` | See 5.2. `entry.debit` and `credit` are öre, which equals minor units, so no scaling. `vat_code` has no field on a line (section 3), so it goes into the line label as `[S25]` or into a side table kept by the importer. `corrects_voucher_id` becomes a reversal pair. |
| `customer` | `party` (base) | `org_number`, `vat_number`, `country`, `email`, `address`. The `party` model decides which fields exist; the importer reads its metadata. |
| `invoice` and `invoice_line` | `invoicing` models | See 5.4. `quantity` is stored in hundredths in OAS and is a whole number in obop; `unit_price` is öre. `vat_rate` has no field on an invoice and is kept beside it. |
| `employee` | `hr_employee` | `identity` is a personal identity number: class `confidential_hr`, never written to a log. `birth_year` is kept. |
| `pay_run` and `pay_line` | payroll package | Depends on stage 6. Skipped until it exists. |
| `document` and `document_meta` | `documents_document` with a file | `sha256` is checked against the file in the documents directory before upload. `vendor`, `amount`, `doc_date` become metadata fields if the target has them. |
| `bank_transaction` | `accounting_bank_statement_line` | `booking_date` to `date`, `amount` to `amount` (öre, positive in), `counterparty` to `counterparty_name`, `reference` to `label`. `status` booked maps to a matched line only if the booking voucher was imported. |
| `time_entry` | `timesheets_entry` | See 5.4. `start_utc` and `end_utc` are instants; the local times and the `tz` column are kept in the description. |
| `project` | `projects_project` | See 5.4. An hourly rate becomes `hourly_rate`; a fixed price has no field; `aliases` is dropped. |

### 5.2 Stated problems

1. **Posted history cannot go through `bulk_create`.** `bulk_create` creates records through the checks of `create`, and a governed state field such as `accounting_move.state` starts at its first option, `draft`. A historic posted entry would need `post`, which is an `accounting.approver` action that needs a human approval, one entry at a time, and is refused unless the entry balances (that part is fine). Importing thousands of vouchers through approvals is not workable. Options, in order of preference: a dedicated operator command that writes a batch of posted entries in one approved operation (core work, not X1); or import as drafts and post in bulk after one approval of the whole import. The first is the target; it needs a design and an owner decision.
2. **Historic numbers.** `accounting_move.number` is assigned at post by a gapless yearly series. An import cannot set it. The OAS number (series letter and number, for example `A17`) is kept in the `reference` field of the entry. Existing records are numbered only by `obop sequences backfill`, which numbers in creation order, so the import must create entries in OAS order.
3. **The hash chain is not portable.** OAS chains `prev_hash` and `hash` over vouchers. The hash covers OAS's own serialisation and ids. obop's records have different ids and no chain (section 9). The importer verifies the OAS chain before reading (and refuses a broken one unless told to continue), then drops the hashes and stores the final hash in the import record, so the origin can be shown later. The old chain does not continue in obop.
4. **Amounts.** OAS stores öre as integers. obop money is minor units. Equal, no conversion; the importer still refuses a value that does not fit.
5. **Dates and ids.** Dates are text `YYYY-MM-DD` in OAS and the same in obop. `bulk_create` takes ids of records, not names, and cannot point at another row of the same file, so the importer creates in dependency order and keeps a map from OAS id to obop id.
6. **Closed periods.** Entries inside a closed fiscal year need the year open at import time, then closed again by the approver. The importer opens nothing itself.
7. **Idempotency.** The import record holds the OAS database fingerprint and a row count per table, so a second run is refused or resumed, not repeated.

### 5.3 What is built (first version)

`obop import oas --from OAS.db [--documents DIR] [--dry-run] [--post] [--default-account-types | --account-types FILE] [--allow-broken-chain] [--db URL] [--token T]`

- **Read-only source.** The OAS file is opened read-only. The OAS hash chain is verified first with the same rule as the OAS `verify` route (numbering without gaps, `prev_hash`, the hash over the voucher); a broken chain is refused unless `--allow-broken-chain` is given. A voucher that does not balance is always refused.
- **Writes through the commands**, as the person who runs it, so every permission and limit applies. Nothing is written before the preflight (chain, balance, account types, receipt hashes) has passed.
- **Account types** (5.1) are confirmed by the person: the run refuses until `--default-account-types` accepts the built-in table (ranges by Swedish chart class, UNVERIFIED) or `--account-types FILE` (`number,type` lines) gives them. A dry run prints the table.
- **Posted history (5.2, items 1 and 2), decided as follows.** Every voucher is created as a draft `accounting_move` in OAS voucher order, with the OAS series and number (`A17`) in `reference`, the description, counterparty, who created and approved it, the corrected voucher and the attached receipts in `narration`, and a VAT code as `[S25]` in the line label. Without `--post` it stops there. With `--post` it runs the real `accounting_move.post` action, one voucher at a time in OAS order, as the importing person; an agent or a token narrowed by scopes is refused, and so is a person without `accounting.approver`. There is no bulk-posting command and no bypass of the approval rule: the approval is the importing person's own, once, for the whole run. JE numbers therefore follow the OAS order, but their `{year}` is the year of the posting (the clock of the run), not of the voucher date; the voucher date and the OAS number stay on the move. The operator command for a batch of posted entries (item 1, first option) is still not built.
- **Check after the run.** The per account debit and credit totals of the imported moves are compared with the totals OAS computes (the SQL of its `trial-balance` report, run on the same file); the line count and, with `--post`, the posted state of every move are compared too. A difference fails the run (exit 1) and says which accounts differ. The check is done by the importer against the file, not by calling an OAS server.
- **Idempotency.** The shared import map (`import_map`, `obop import-map search|get`, spec/cli.md "Import map") remembers what exists. Every record the importer makes has one entry: source system `oas:<16 hex of the company name and organisation number>`, source table the OAS table (`company`, `account`, `journal`, `voucher`, `customer`, `document`, `project`, `activity`, `time_entry`, `invoice`) and source id the OAS id; the id of a voucher, an invoice or a time entry is `<id>#<hash>`, which is how a change in the file is noticed. The company, accounts, journals, parties and vouchers are made with `bulk_create` and a `source`, so a record and its entry are written in one transaction (the moves in one call per 1,000 vouchers, then their lines in the same way; the call limit `OBOP_BULK_PER_MINUTE` is waited out). A receipt has a file field, which `bulk_create` does not take, so its entry is written right after the record. An existing account or journal that is matched by its code gets an entry too. A re-run creates only what has no entry (so a failed or draft-only run can be continued, and `--post` can follow later; a move that has no lines because a run stopped between the two calls gets them from the next run), refuses if a voucher that was imported has changed in the file, and refuses a move that has the same reference in the same journal but no entry (an interrupted run or a hand entry). A run that changed something also leaves one `oas_import_run` record with the last hash of each series. Earlier versions kept a private table `oas_import_map`; a real run adopts its rows (when their record still exists) into the shared map and empties it, a dry run only reads them. Tested against generated data only, never a real OAS file.
- **Receipts** become `documents_document` records (kind other, confidentiality internal) with the file as the attachment. Each file is found under `DIR/ab/abcdef...` (or `DIR/abcdef...`), hashed, and compared with the SHA-256 and the size OAS recorded; a mismatch or a missing file is refused before anything is written. The vendor, amount and date go into the summary text. Without `--documents`, receipts are not imported and the report says so.
- **Customers** become `party` records; organisation number, VAT number, address and country go into `notes` because `party` has no fields for them.
- **Company** becomes `accounting_se_company` when that package is installed. OAS has no fiscal year start or VAT period, so the importer sets month 1 and quarterly and says so; confirm them.
- **Journals.** One `accounting_journal` (kind general, code = the OAS series letter) is created per series, or an existing journal with that code is used.
- **Not imported, and always listed with row counts in the report** (dry run included): employees, payroll, VAT configuration, bank transactions and matches, unapproved ledger drafts, the periods OAS billed without time entries, the audit log and the OAS accounts and tokens. Columns without a target field (company contact name and phone, payment info, hashes) are listed too. Correcting vouchers stay ordinary moves with a note; they are not turned into reversal pairs.
- **Not done:** a closed fiscal year is not opened or closed by the importer (a post that the command refuses stops the run and a re-run continues; not tested against a closed period); no run against a real OAS database or a real Entra/production instance; `corrects_voucher_id` as `reverse` is not built.

### 5.4 Projects, time, invoices and credit notes

Built in `crates/modules/obop-import-oas/src/work.rs` (what the file holds) and `work_import.rs` (what becomes of it).

- **Projects** become `projects_project`, active or, when archived, done, with the customer (the OAS client matched by name) and the hourly rate when it is in the instance currency. A project with the same name is used as it is. An entry in obop belongs to a task, so each project gets one `projects_task` per activity that has time on it.
- **Time** becomes `timesheets_entry` on the local day of its start, in whole minutes (seconds are rounded), with the importing person as `worker` and the start, end, zone and OAS author in the description. Running and deleted entries are not imported and are counted. An entry longer than 1440 minutes stops the run. Time that is not invoiced arrives as a draft, to be submitted and approved like any other.
- **Issued invoices and credit notes keep their OAS number** (`F12`, `K7`). `invoice.post` would number them again and book them a second time, so they do not go through it: the draft and its lines are made with the commands, and the importer then closes it in one batch, which sets `posted` and the number and writes the links. No number of obop's own series is used. This is a posting, so it happens only with `--post` and needs `invoicing.manager`; without it the invoices, and the time they billed, wait and the report says so.
- **Links.** The voucher of an invoice (`invoice_posting`), found by the text, date and amount OAS gave it, because OAS keeps no link once a ledger draft is approved; an invoice without one is imported unbooked and listed, and a later `--post` run links it once OAS has approved the draft. The original of a credit note (`invoice_credit`). The invoice of each billed entry (`time_billing`), so it cannot be billed again; that entry is also submitted and approved. A later run frees the time of an invoice that OAS has credited since.
- **Lines.** A quantity with a fraction becomes one unit at the line's amount, with the original quantity and price in the text. A credit note has negative unit prices.
- **What an obop invoice has no field for** (VAT rate, net, VAT and gross, service date, notes, units, the customer as printed, who issued it) is kept as an `oas_invoice_original` row with the invoice's id. It is in the database and its backups and has no page or command yet. The OAS file and the printed invoices stay the legal originals. Payments are not in OAS as records and are not imported.
- **Checks.** Before anything is written: a missing customer, number or line, a number that obop already uses, and an invoice that changed since it was imported are refused. Afterwards the number, state and net of every invoice and the minutes and billing link of every entry are compared with the file; a difference fails the run. A time entry that changed or was deleted in OAS after its import is reported and not updated.
- UNVERIFIED against Swedish rules on archiving and moving invoices between systems.

## 6. Stage 5: invoices

OAS issues invoices with a gapless series `F`, a snapshot of the customer, a locked issued state and a draft ledger voucher. obop has the `invoicing` module for posting and numbering. Not built: the link from an issued invoice to an `accounting_move`, Swedish VAT on the invoice (the OAS limit is domestic customers at 25, 12 or 6 percent only), credit notes, EU and export invoices, and payment matching. Work order: the link to the ledger first, then credit notes, then EU and export cases once the codes are verified.

### 6.1 The first slice: booking on post and `invoice_posting.create_move`

Built in `crates/modules/obop-finance/src/invoice_posting.rs` (typed commands on REST, MCP and `obop call`). For a **posted** invoice (one with its number) it creates a **draft** `accounting_move` and its lines.

**Booking on post** (owner ruling of 2026-11-17): the company's booking settings are `invoice_posting_setting.get|update` (kept in the settings row `obop_setting/company` under `invoicing`, apart from the instance settings that the back office saves whole; `update` needs `accounting.manager`; the back office page is Accounting, Invoice booking): `book_on_post` (on unless turned off), `journal`, `receivable_account`, `revenue_account`, `tax` and an optional `vat_account`, each stored as the id of the record it names. While `book_on_post` is on and the four are set, posting an invoice (the `post` action, or an `update` that moves the state to posted) books it: a guard plans the booking before the post and runs the create checks below on it without writing (`Dispatcher::check_created`), so a booking that would be refused (a closed period, a closed account, an inactive journal or tax, a customer record that is gone, no positive amount) refuses the post and nothing changes, and an observer writes the move, its lines and the link right after the post in the same call. The entry is dated on the invoice's `issue_date` (the one the posting call gives, when an `update` posts and changes it), else today in the platform zone. The invoice total (its lines carry no tax) is taken as the net and the VAT is added to it for the receivable, unless the tax has `price_included`: then the total is the gross, the VAT is taken out of it and the receivable is the total; the settings take only a sales tax, and a purchase tax is refused. An invoice without an issue date gets the entry's date as its issue date in the same batch, so the two agree (`create_move` does the same, and without a `date` books such an invoice on today). Only a call that takes the invoice from draft to posted books it; an `update` that repeats `state = posted` on an invoice posted earlier books nothing. A post refused because of a closed period says so in the language of the request and names the fix (an issue date in an open period). The move, its lines and the link are written in one batch, and the move and its lines go through every check of the generated `accounting_move.create` and `accounting_move_line.create` (`Dispatcher::create_checked`: fills, kinds, required fields, references and their filters, limits, the guard) besides the checks listed above and the balance; a booking those checks refuse writes nothing. No audit row of `accounting_move.create` is written (the call that posted, or `create_move`, is the record). Booking on post makes the entry as the person who posted, with the `accounting.user` group the settings lend for that write, so an invoicing clerk's post is booked. Without the settings, or with `book_on_post` off, an invoice is posted and not booked, as before. A posted invoice shows its entry, or a "Book to ledger" button that runs `create_move`, in its record panel; `invoice_posting.get` (`invoice`: id or number) answers `booked` and the move's id, state and number.

`create_move`, for an invoice that was posted unbooked:

- the caller names `journal`, `receivable_account`, `revenue_account`, `tax` (an `accounting_tax`) and `date`, or leaves them to the booking settings and the invoice's `issue_date`; the VAT account is the tax's `tax_account_id`, or `vat_account` when given. Nothing is built in (no BAS account, rate or code, D34); a missing or unknown one is refused in words;
- lines: one receivable debit (net plus VAT), one revenue credit per invoice line carrying the `tax_id`, one VAT credit carrying the same `tax_id`, so `vat_computation.compute` (section 3.2) finds the base and the VAT once the move is posted and the tax has an `accounting_se_vat_code`. The command notes when no code has that `tax_id`;
- amounts are integer minor units; VAT is the net total times `rate_bp`, rounded half up once on the total (not per line); a zero rate gives no VAT line; credit notes (a negative line) and a non-positive total are refused;
- idempotent: a row of `invoice_posting` (invoice id, move id) is the link, and its id is the invoice id; the move, its lines and the link are written in one batch of the store, so a second run for the invoice, also a simultaneous one, is refused and writes nothing;
- the receivable line carries the invoice's party and due date (`due_on`), so the Overdue filter of the journal items finds it;
- governed: the move is a draft and gapless numbering is untouched. Posting is `accounting_move.post` (`accounting.approver`, approval). An agent may only `dry_run`;
- UNVERIFIED: nothing is checked against Swedish invoice requirements or the VAT act; the invoice currency is not compared with the ledger's; one tax for every line; there is no customer snapshot, payment term, OCR number, e-invoice or payment state on the invoice. Gaps in the surfaces: docs/ISSUES.md K60.

### 6.2 `invoice_credit.create`

Built in `crates/modules/obop-finance/src/invoice_credit.rs` (typed command on REST and MCP, like `invoice_posting.create_move`; the idea comes from OAS `credit_invoice`, not its code). The caller names `invoice` (id or number) and optionally `date` (default: the date of the original move).

- needs a **posted** invoice with an `invoice_posting` move that is not cancelled; a draft or cancelled invoice, an invoice without a move, a credit invoice (it is the `credit_invoice_id` of a link) and an invoice that already has a credit are refused in words, nothing is written;
- creates a **draft** credit `invoice` (same party and currency) with the original lines: same description and quantity, **negative `unit_price_minor`**. `invoice_line.quantity` is a whole number and `total_minor` is the sum of line amounts, so a negative unit price is the simplest correct form; the credit total is negative. `invoice.post` accepts any non-zero total, so the credit invoice can be posted (and gets the next number of the series);
- creates a **draft** `accounting_move` in the journal of the original move that swaps debit and credit of every line of the original move (account, label and `tax_id` kept, so a posted reversal nets the VAT base and VAT out of `vat_computation.compute`). It is not posted: posting is `accounting_move.post`;
- idempotent: a row of `invoice_credit` (original id, credit invoice id, move id) is the link. The check and the link write are not one transaction (as K60);
- when the original was built by `time_billing`, its link rows are deleted, so the entries are billed again by the next `time_billing.create_invoice`; the answer says how many (`freed_entries`). If the credit invoice is later cancelled the entries stay freed and the link stays, so the original cannot be credited a second time;
- governed: needs `invoicing.user` and `accounting.user`; an agent may only `dry_run`. Integer minor units, no float;
- UNVERIFIED: nothing is checked against Swedish credit note rules (required wording, reference to the original, VAT reporting period of the reversal) or the VAT act. Gaps: docs/ISSUES.md K64.

## 7. Stage 6 to 8: payroll, receipts and bank, time

- **Payroll and AGI.** OAS computes gross, preliminary tax (entered per person), employer contributions by age class, a locked pay run that proposes a voucher, and an AGI XML file it says validates against Skatteverket's published schema. Planned as a new later package. Every rate, age class and the XML layout are UNVERIFIED and must be checked by the owner. Taxable benefits, absence and holiday pay, and the tax tables are not built in OAS either.
- **Receipts and bank.** OAS keeps receipts by content hash, imports a bank CSV, and proposes scored matches between bank lines and receipts. obop has `documents` and `accounting_bank_statement_line` with `match`, `reconcile` and `unmatch` actions. Not built: the scoring, the bank CSV import for Swedish formats and the booking of a bank line as a draft entry. A suggestion engine needs a command (X2), not a model.
- **Time tracking.** OAS has projects, activities, a timer and time entries billed once. The `timesheets` package covers time entries. The rule that an entry is billed at most once and the invoice built from tracked hours are the first slice, 7.1.

### 7.2 `time_billing.create_invoice`

Built in `crates/modules/obop-finance/src/time_billing.rs` (typed command on REST and MCP, like `invoice_posting.create_move`; `obop call time_billing create_invoice ...` on the command line; the back office button Bill time on a project, `web/apps/backoffice/src/apps/projects/BillTime.tsx`, previews with `dry_run` and then creates). `timesheets_entry` has minutes, a billable flag and an approval state but no rate or customer. The caller names `project` (id, code or name), `from` and `to` (YYYY-MM-DD), and may name `customer` (a `party`, id or name) and `hourly_rate_minor` (integer minor units per hour); what it leaves out comes from the project, which since projects 0.6.0 has `customer_id` and `hourly_rate` (K62), and a run without either is refused in words. Optional `currency`, default the instance currency (before: `SEK`); optional `per`: `entry` (default) or `task`.

- picks entries of the project's tasks that are billable, dated inside the period and not yet linked; a billable entry in the period that is not `approved` refuses the whole run in words (nothing is written); no qualifying entry, a rate of zero or less, an unknown customer or project, a missing date and a non-positive minute count are refused too;
- creates a draft `invoice` and one `invoice_line` per entry, or with `per = task` one per task whose minutes are added up first and priced once (quantity 1, unit price the line amount, because the line quantity is a whole number). Amount is `minutes * rate / 60` rounded half up per line in integer minor units; hours are shown as an `obop_values::Decimal` with two places. No float;
- `per=hours` bills the period as ONE line: quantity is the total minutes rounded UP to whole hours, unit price is the hourly rate, so the invoice reads like a consultant invoice (OAS `from_time`). Every entry is still linked, so none is billed twice. `description` sets the line text; the default is `Datakonsult - <project>, <from> till <to>`. The default `per=entry` is unchanged.
- idempotent: one `time_billing` row (entry id, invoice id) per billed entry, keyed by the entry and written in one batch; an entry is never billed twice, also by two simultaneous runs (the run that loses cancels its draft invoice). `time_billing.get` (`entry`) answers `billed` and `invoice_id`;
- governed: needs `invoicing.user` and `timesheets.manager`; an agent may only `dry_run`. The invoice is a draft; posting is `invoice.post`;
- UNVERIFIED: no VAT, issue or due date, and no check against Swedish invoice rules. Gaps in the surfaces: docs/ISSUES.md K62.

### 7.1 The first slice: `bank_matching.suggest` and `bank_matching.book`

Built in `crates/modules/obop-finance/src/bank_matching.rs` (typed commands on REST and MCP, like `invoice_posting.create_move`).

- `suggest` is read only. For each `accounting_bank_statement_line` that is `unmatched` and has no link row, it lists the posted invoices that are not yet matched and whose amount equals the line exactly, and flags whether the invoice number appears in the bank's label (case-insensitive); such matches come first. The invoice amount is the total debit of its `invoice_posting` move (gross) when that move is not cancelled, else the net of its lines (`basis` says which). Money in only; integer minor units, no fuzzy matching, at most 200 lines.
- `book` creates a **draft** `accounting_move` in the line's journal: the bank account (`bank_account`, or the journal's `default_account_id`) against the `counter_account` you name, debit for money in and credit for money out. An optional `invoice` must be posted, unmatched and of exactly the line's amount, and sets the move's partner. Missing input, an unknown account, a line that is not `unmatched`, a second booking of the line or of the invoice are refused in words; nothing is built in (D34).
- idempotent per line: a row of `bank_matching` (bank line id, invoice id, move id) is the link, and its id is the bank line's id, so a second booking of the line (also a simultaneous one) is refused by the store and the draft move of the run that lost is cancelled. `bank_matching.get` (`bank_line`) answers `booked` and the link with the move's state.
- `unbook` (`bank_line`) takes a booking back in one batch of the store: the draft move is cancelled, the line goes back to `unmatched` (from `matched`), its `settles_line_id` and its `move_line_id` (when that is a line of the move) are emptied and the link is deleted, so the invoice is offered and can be paid again. A posted or reversed move (reverse it instead), a reconciled line and a move dated in a closed period are refused. An agent may only `dry_run`. The bank transaction's record shows "Undo booking" while its entry is a draft.
- governed: the move is a draft; posting is `accounting_move.post` (`accounting.approver`, approval). An agent may only `dry_run`. The bank line's own `state` is not changed (the `match` and `reconcile` actions stay separate).
- UNVERIFIED: nothing is checked against Swedish bookkeeping rules; no partial or combined payments, credit notes, currencies, fees or receipts. Gaps in the surfaces: docs/ISSUES.md K61.

## 8. BAS: what the package takes later

A BAS file supplied by the licensee is read by a command (not part of this PR) that creates `accounting_account` records and, with the user's confirmation, fills the `vat_account_id` of the VAT codes. The file stays on the licensee's machine; it is never committed or bundled. Until then the user types accounts in.

## 9. Immutability and the hash chain

OAS makes vouchers append-only with database triggers and a hash chain. In obop "immutable once posted" is not enforced by X1: the state is governed, but other fields of a posted entry can still be edited by anyone with the write group (MODULES.md section 10). The record history of D75 and the key in K5 are what this stage waits on; the first slice of D75 tracks nothing yet. Until that exists, the package is not suitable as the only copy of statutory books for a company that must show unchangeable vouchers. Note: the issue number K5 is as given in the task brief; `docs/ISSUES.md` K5 currently names a backup finding, so confirm the number before this is cited elsewhere.

## 10. Order of work

1. This PR: the package and this document. Check: `obop modules check packages/accounting_se.toml` and `--complete` with the Swedish labels.
2. Bundle the package in the catalogue (needs the labels in the other six languages, the catalogue tests updated, and a decision whether `requires_core` may be `^0.2.1` for a bundled package; see the PR notes).
3. `obop-sie` export, then import.
4. The operator command for posted history (5.2, item 1), then `obop import oas`.
5. A report builder (X2 or a command) that fills VAT report lines from ledger entries.
6. Invoices to the ledger, then payroll, receipts and bank matching.
7. An owner check of every box, code and rate against Skatteverket and the SIE specification, recorded as `verified` in the data.
