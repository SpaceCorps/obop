# How to write a module

> **Licence update, 2026-12-28.** This version uses [AGPL-3.0-only](https://github.com/SpaceCorps/obop/blob/main/LICENSE). The [owner update](DECISIONS.md) supersedes earlier Apache guidance about obop below. Third-party licences are unchanged.

Audience: a developer or a business analyst who wants to add an app to obop without writing Rust. Everything here is checked against the code (`crates/kernel/obop-pkg-manifest/src/manifest.rs`, `installer.rs`, `marketplace.rs` and the command layer in `obop-commands`). The tutorial module is a real file, `docs/modules/assets.toml`, and the end-to-end test `the_tutorial_module_and_its_documented_errors_are_real` in `crates/obop/src/main.rs` installs it and triggers every error quoted in section 3.5.

## 1. What a module is

A module (also called a package) is one text file, `obop.toml`. It declares **models** (record types), their **fields** (each with a kind, a data class, a description and a permission group) and **actions** (state transitions that can also assert, create, change and adjust other records). Installing it registers the models with the one command dispatcher, so the same module is immediately available as REST endpoints, MCP tools for agents, CLI commands and backoffice screens (list, kanban, form, status bar, buttons), with masking, permission checks and agent approval applied for free (D29, D41, D45, D46).

### Tiers

| Tier | What it can contain | Status |
|---|---|---|
| X1 declarative | Models, typed fields, data classes, permission groups, state-transition actions with assertions and effects, computed fields, unique fields, sequences, row-level access. No code. | Built (this document; D45, D47, D56 to D58) |
| X2 CEL | Richer expressions stored in data: modifiers, policies, date arithmetic, validation across records. The small expression language of section 3.8 is its first part. | Partly built (D56, D57, and the first slice of D88: model rules over the record's own fields and `[model.no_overlap]`); Proposed (D88, not built): model rules that read one parent record |
| X3 Wasm | A named record command checks one stored integer with a WebAssembly component. | Requires an operator grant and a separate validator process. |
| X4 remote | A named command sends selected non-personal scalar fields to a fixed HTTPS endpoint. | Requires an operator grant and a webhook signing key. |

An administrator can install a package at runtime. Installation never executes a component or contacts a remote app. A package can request up to 16 explicit commands through `[[model.extension]]`. The plan shows their roles, inputs and targets. Each command needs a separate operator grant bound to the database and manifest digest. See [Package extensions](PACKAGE-EXTENSIONS.md) for a runnable example.

### What ships

Built-in modules (Rust crates, not removable): `base` (model `party`), `product` (`product`), `crm`, `sales` (`sale_order`), `invoicing` (`invoice`), `connectors` (`connection`, `consent`, the provider catalogue and the other records of docs/CONNECTORS.md), `mileage` (`mileage_trip`, `mileage_point`: trips recorded by the Mileage app and reviewed in the back office, docs/spec/mobile.md 8.6). Bundled packages in `packages/*.toml` (installed from the Customize app or `obop modules install-from ID`). Built-in modules version with the core (the version of the running core, D55); every bundled package declares `license = "AGPL-3.0-only"`, a `requires_core` range (`"^0.2"`, or `"^0.2.1"` for `accounting_se`), its own version and its dependencies with ranges:

| Package | Needs | What it holds |
|---|---|---|
| `accounting` | base | Chart of accounts, journals, taxes (basis points), fiscal years and periods, journal entries and lines, bank statement lines. Posting and closing need approval and `accounting.approver` |
| `accounting_se` | accounting | Swedish company data, voucher series, VAT codes, VAT return boxes and a VAT report per period; all VAT mappings are unverified |
| `appointments`, `documents`, `expenses`, `fleet`, `helpdesk`, `manufacturing`, `projects`, `purchase`, `inventory`, `subscriptions`, `timesheets`, `hr` | varies | Services, supply chain and people apps |
| `planning` | hr | Roles, shift templates, shifts (open, published, confirmed) |
| `equipment` | base, hr | Company devices and who holds them, with a history; receipts that add devices with their prices; software tools, their seats and what they cost. Prices are for `equipment.manager`; retiring or losing a device needs approval |
| `field_service` | base, product, hr | Jobs with site, technician, parts used, signature flag |
| `pos` | base, product, inventory | Point-of-sale config, sessions, orders, lines, payments; refunds and session close need approval |
| `ecommerce` | base, product | Categories, listings and translations, shipping methods, discount codes, web orders and lines; public shop and checkout when the site is enabled; refunds need approval |
| `website` | none | Pages, menu items, blog posts, form submissions and translations; served publicly when the site is enabled (docs/STOREFRONT.md) |
| `email_marketing` | none | Lists, contacts with consent, campaigns with statistics; marking a campaign sent needs approval, and no email is sent |
| `sign` | documents (from 0.2.1, D92) | Templates and signature requests; a request about a Document is signed through a link (docs/SIGN.md) |
| `sign_docuseal` | sign | DocuSeal signing events next to the requests; needs the DocuSeal connector (docs/SIGN-DOCUSEAL.md) |
| `dashboards` | none | Dashboards and widgets as data (schema in section 9) |
| `knowledge` | none | Article tree |

## 2. Tutorial: an asset register

We build `assets`: categories of equipment and the individual assets, with a holder, a life cycle and a retire step that needs approval. The full file is `docs/modules/assets.toml`. It is shown in pieces; the pieces concatenated are the file.

### 2.1 The `[module]` table

```toml
[module]
id = "assets"
version = "0.1.0"
name = "Assets"
summary = "A register of company equipment with a holder and a life cycle from stock to retired."
description = "A register of company equipment: categories, individual assets with a holder, and a stock, assigned, in repair, retired life cycle. Purchase prices are visible to managers only; retiring an asset needs a human approval."
author = "Example Ltd"
license = "AGPL-3.0-only"
homepage = "https://example.com/assets"
keywords = ["assets", "equipment"]
categories = ["productivity"]
maturity = "beta"
requires_core = "^0.2"

[module.dependencies]
base = "^0.2"
```

`id` names the module and prefixes everything it owns: every model must be called `assets` or `assets_<something>`, and by convention permission groups are `assets.<role>`. `version` is a semantic version (`0.1.0`, or `0.2.0-beta.1`); a later install of the same id must have a higher version. `name` is what the app launcher shows. `description` is shown in the module panel and is required; `summary` is the one line (at most 140 characters) on the module's card. `license` is an SPDX expression and `requires_core` says which core versions the module runs on (section 3.1). `[module.dependencies]` lists the modules that must be installed, each with the versions it accepts; because `assets_asset` has a ref to `party` (a built-in model of `base`), we depend on `base`. Built-in modules version with the core, so `base = "^0.2"` is checked against the core version.

### 2.2 A simple model

```toml
[[model]]
name = "assets_category"
description = "A kind of asset, for example Laptops or Vehicles"
read_group = "assets.user"
write_group = "assets.manager"

  [[model.field]]
  name = "name"
  description = "Category name"
  class = "none"
  required = true

  [[model.field]]
  name = "useful_life_years"
  description = "How many years assets of this kind are expected to last"
  class = "none"
  kind = "number"
```

A model needs a description and two groups: people holding `read_group` can read records (`get`, `list`, `search`); people holding `write_group` can `create`, `update` and `delete`. The write group does not include the read group: someone who holds only the write group cannot list the records, so give a manager both groups (the People screen does, for Manager). Every field needs a description and a data class. `class = "none"` is how you say "this is not personal data and not otherwise sensitive"; it must be written out. `required = true` makes the server refuse a create without the field. Fields default to `kind = "text"`.

Each model automatically gets nine commands, with the same names on REST, MCP and the CLI: `<model>.get`, `.list`, `.search`, `.create`, `.bulk_create`, `.update`, `.delete`, `.bulk_upsert` and `.bulk_delete` (the last two are D103, PROPOSED, and are described after `bulk_create` below). Records get an `id` assigned by the server. `list` and `search` take the optional `filter`, `order`, `limit` and `offset` of section 4.1; `delete` removes a record that no other record refers to and, being destructive, is only *proposed* by an agent. A field that is the target of an action is governed (section 6.1): `create` and `update` cannot set it freely.

`bulk_create` (D70) makes up to 1,000 records in one call, from `rows` (a list of objects) or `csv` (the text of a CSV file whose header names the fields). Each row gets exactly the checks of `create` (kinds, field limits (D90: a row over a limit is named by its number and the limit, without the `limit_violated` code; a call in the default `all_or_nothing` mode answers a 400 that names the first five rows and creates nothing, while `partial` mode and `dry_run` answer a success whose `errors` list names every refused row), required fields, references the caller may see, governed fields starting at their first option, unique values also among the rows of the call, sequences, `own` defaulting to the caller, the row-level rule that a creator may not make what they could not then see; computed and numbered fields cannot be set), the write group of the model is the permission, and an agent needs approval exactly where `create` would. The call is all or nothing unless `mode` is `partial`; `dry_run` checks without writing; `idempotency_key` makes a retried call return the first answer. A CSV file is UTF-8 (a byte order mark is dropped), separated by commas or semicolons, at most 1 MiB; references are the **id** of the record they point to (the back office's Import dialog also takes the record's name and sends its id, D70 amendment, PROPOSED; there is no way to point at a record of the same file, and no remapping of ids); `number` and `money` cells are whole numbers (money in minor units such as cents: a decimal point is an error); a `decimal` cell is written with a point and no thousands separator (`12.50`) and, when it has more fractional digits than the field's `scale`, is rounded with the field's `round` mode, or is an error where the field has none; yes/no fields take `true`, `false`, `yes`, `no`, `1` or `0`; dates are `YYYY-MM-DD`; a `datetime` cell is an RFC 3339 instant with an offset or `Z` (`2026-03-29T03:30:00+02:00`); an empty cell leaves the field out, while a cell of only spaces is an error for a `decimal` or `datetime`; **image and file fields cannot be imported** (upload and attach them one record at a time). A module needs to do nothing to get it, and a model that its caller cannot `create` does not offer it.

`bulk_upsert` and `bulk_delete` (D103, PROPOSED) write up to 1,000 records of a model in one call, in one transaction. `bulk_upsert` takes `rows` or `csv` as `bulk_create` does and `key`: `id` (the default; each row carries the id of a record that exists, an unknown id is refused as "no such record" and nothing is created under an id the caller chose) or the field names of one unique rule of the model (a row whose key is stored updates that record, any other row creates one; two rows with the same key are refused). Each row gets the checks of `update` or `create` and, on top of them, the guards of the model's `create`, `update` and `delete` run on the row, so a bulk call is refused exactly where the single write would be; a model whose single command a module wraps refuses the bulk command. A row that changes nothing writes nothing (no history entry, no audit entry) and is counted as `unchanged`; the answer counts `created`, `updated`, `unchanged` and `failed` and lists an outcome and an id for each row. `bulk_delete` takes `ids` or `rows` of keys; a record that is not there, or that the caller may not see, is counted as `missing`; a record that is referred to or numbered without gaps is refused; an agent only proposes the call. Both take `mode`, `dry_run` and `idempotency_key` as `bulk_create` does, count against `OBOP_BULK_PER_MINUTE`, and write one `security_event` entry for every record they create, update or delete (kinds `record_bulk_created`, `record_bulk_updated` and `record_bulk_deleted`, with the names of the changed fields and never their values) and, for a model whose history is on, one history entry for every record that changed, with the batch id.

### 2.3 The main model: kinds, refs, a field-level group, personal data

```toml
[[model]]
name = "assets_asset"
description = "One piece of equipment the company owns"
read_group = "assets.user"
write_group = "assets.user"

  [[model.field]]
  name = "tag"
  description = "Inventory tag stuck on the asset, unique by convention"
  class = "none"
  required = true

  [[model.field]]
  name = "name"
  description = "What the asset is, for example MacBook Pro 14"
  class = "none"
  required = true

  [[model.field]]
  name = "category_id"
  description = "The category of the asset"
  class = "none"
  kind = "ref"
  to = "assets_category"

  [[model.field]]
  name = "supplier_id"
  description = "The contact the asset was bought from"
  class = "none"
  kind = "ref"
  to = "party"

  [[model.field]]
  name = "replaces_id"
  description = "The older asset this one replaced"
  class = "none"
  kind = "ref"
  to = "assets_asset"

  [[model.field]]
  name = "purchased_on"
  description = "Purchase date (YYYY-MM-DD)"
  class = "none"
  kind = "date"

  [[model.field]]
  name = "purchase_price"
  description = "Price paid (minor currency units, e.g. cents)"
  class = "none"
  kind = "money"
  group = "assets.manager"

  [[model.field]]
  name = "holder"
  description = "Name of the person who has the asset"
  class = "internal"
  personal_data = true

  [[model.field]]
  name = "notes"
  description = "Free-text remarks"
  class = "none"
  kind = "longtext"

  [[model.field]]
  name = "state"
  description = "Life cycle: in_stock, assigned, in_repair, retired"
  class = "none"
  kind = "select"
  options = ["in_stock", "assigned", "in_repair", "retired"]
  required = true
```

Things to notice:

- `category_id` refs a model of the same package (`assets_category`); it is checked when the file is parsed. `supplier_id` refs `party`, which belongs to `base`: that is why `base` is in `[module.dependencies]`, and the installer also checks at install time that `party` is registered. `replaces_id` points at its own model, which is allowed (a ref to itself is optional here; it could not be `required`, because the first record could never be created).
- `purchase_price` has `group = "assets.manager"`. A person who holds only `assets.user` does not see this field at all (it is absent from `/api/meta` and from reads). The default group of a field is the model's `read_group`.
- `holder` is a person's name, so `personal_data = true` and the class cannot be `none`. `internal` ("non-public business data about people and work") fits.
- `state` is the conventional status field. For a `select` called `state` the options are the status order, and the UI draws them as a status bar and kanban columns.

### 2.4 Actions

```toml
  [[model.action]]
  name = "assign"
  description = "Hand the asset to a person"
  field = "state"
  from = "in_stock"
  to = "assigned"

  [[model.action]]
  name = "take_back"
  description = "Take the asset back into stock"
  field = "state"
  from = "assigned"
  to = "in_stock"

  [[model.action]]
  name = "send_to_repair"
  description = "Send an assigned asset to repair"
  field = "state"
  from = "assigned"
  to = "in_repair"

  [[model.action]]
  name = "retire"
  description = "Write the asset off for good (manager only)"
  field = "state"
  from = "in_stock"
  to = "retired"
  group = "assets.manager"
  approval = true
```

Actions belong to the `[[model]]` above them (they are written after its fields). `asset.assign` takes `{ "id": ... }`, checks that `state` is `in_stock` and sets it to `assigned`. Called again, it fails: `state must be in_stock to do this, it is "assigned"`. `retire` is restricted to `assets.manager` and has `approval = true`: a human with that group runs it directly, but an AI agent can only *propose* it; a human then approves the proposal (section 6).

### 2.5 Try it

```sh
cd src
cargo run -- modules install ../docs/modules/assets.toml --db sqlite:///tmp/x.db
# installed assets 0.1.0 (models: assets_category, assets_asset; groups: assets.manager, assets.user)
cargo run -- modules list --db sqlite:///tmp/x.db
```

Installing it again fails with `assets 0.1.0 is already installed`. Edit `version` to `0.2.0` and it upgrades in place. In the backoffice open Customize, Modules, Marketplace, "Upload your own package" and pick the file: the page checks it and shows what installing it would do before anything happens. Then find "Assets" in the app launcher. Note that `platform.admin` holds every group, so an admin sees all of it; create a user with `--groups assets.user` to see what an ordinary employee sees.

## 3. Manifest reference

The file is TOML, at most **256 KiB**, with at most **50 models** and **200 fields in total** across all models. Unknown keys anywhere are errors (`invalid obop.toml: unknown field ...`). Identifiers (`id`, model, field and action names, and both halves of a group name) are lowercase ASCII letters, digits and `_`, start with a letter, at most 40 characters.

### 3.1 `[module]` (one, required)

| Key | Type | Required | Rules |
|---|---|---|---|
| `id` | string | yes | Identifier. Must not equal a built-in module id. |
| `version` | string | yes | A semantic version: `major.minor.patch`, optionally with a pre-release (`1.0.0-rc.1`). Numbers have no leading zeros. |
| `name` | string | yes | Not blank. |
| `description` | string | yes | Not blank. |
| `summary` | string | no | One line, at most 140 characters: the text of the module's card, and of its tile on the home screen (two lines there, so keep it short; the apps obop ships have a shorter line of their own). Without one the card shows the first sentence of the description. |
| `author` | string | no | At most 100 characters. Shown in listings. |
| `authors` | array of strings | no | At most 10 names. Shown with `author`. |
| `license` | string | **catalogue: yes** | An SPDX expression (`Apache-2.0`, `AGPL-3.0-or-later`, `MIT OR Apache-2.0`, `GPL-3.0-only WITH Classpath-exception-2.0`), `LicenseRef-<name>` for your own terms, or `proprietary` / `UNLICENSED`, which are allowed and flagged on the card. Required for packages in the bundled catalogue and the marketplace; optional (with a warning) for an upload. |
| `homepage`, `repository`, `documentation`, `support` | string | no | `https://` URLs only, at most 200 characters, no spaces. |
| `keywords` | array of strings | no | At most 10; each 2 to 24 characters of lowercase letters, digits and `-`; unique. Searchable. |
| `categories` | array of strings | no | At most 3 of `finance`, `sales`, `supply-chain`, `people`, `services`, `marketing`, `productivity`, `platform`, `other`. |
| `icon` | string | no | The name of a built-in icon (lowercase letters, digits, `-`). An unknown name falls back to a generic icon; by default the icon follows the module id. |
| `maturity` | string | no | `stable`, `beta` or `experimental`. Nothing is shown when absent. |
| `requires_core` | string | **yes (D63)** | The core versions the module runs on, a semver range such as `"^0.2"` or `">=0.2, <0.4"`. Required for every package, upload or not: missing, empty and unsatisfiable ranges are refused. A range with no upper bound (`"*"`, `">=0.2"`) is a warning for an upload and an error for the bundled catalogue and the marketplace. An install on a core that does not satisfy it is refused. |
| `changelog` | string | no (D63) | The release notes of this version, plain text, at most 8000 characters. Shown before an update, in the plan dialog and the Versions tab. The first version cited in the text must equal `version` (a mismatch is a bug). |
| `depends` | array | no | **Retired (D63).** The any-version shorthand is refused with a message that says what to write instead: every dependency names the versions it supports in `[module.dependencies]`. |
| `network_destinations` | array | no | List each DNS host of a remote command once. Keep empty or omit when the package has no remote command. |

Since D63 `requires_core` and a range for every dependency are required; the other keys of D55 stay optional. Unknown keys are still errors.

#### `[module.supported_modules]`: optional integrations

An extension may declare which other modules and versions it interoperates with, without needing them to be installed. For example:

```toml
[module]
# ... id, version, name, description, license, requires_core ...
launcher = false

[module.dependencies]
base = "^0.2"

[module.supported_modules]
helpdesk = "^0.2"
crm = "^0.2"
```

These ranges are informational catalogue metadata, not dependency-resolution constraints: no optional module is installed, required, granted permissions or allowed as a reference target by this table. It cannot list the package itself or a required dependency, and accepts at most 20 distinct module ids with valid semantic version ranges. Catalogue entries require bounded ranges. An unavailable or incompatible optional integration never blocks installing, updating or uninstalling a package. `launcher = false` identifies an extension without a standalone launcher app. A model-free declarative extension is permitted, but cannot run provider code or reach the network. A provider adapter or a native capability must implement each advertised integration; metadata alone does not establish a working integration. Only advertise versions actually supported. Older cores that do not recognise the key reject it; set `requires_core` to a core release that implements this field.

#### `[module.dependencies]`: other modules, with versions

```toml
[module.dependencies]
base = "^0.2"           # a built-in module: checked against the CORE version
projects = ">=0.3, <1"  # a package: checked against its installed version
```

The table maps a module id to the **range of versions of it that this module supports**, a string that is required for every dependency (an empty string, a range nothing satisfies such as `">=2, <1"`, and the retired `depends = [...]` shorthand are errors that name the dependency). A wildcard `"*"` parses but promises to work with every future version, so it is a warning for an upload and an error for the catalogue (`obop modules check --catalog`). The range is enforced both ways: installing or updating the module checks it against what is installed, and updating, rolling back or uninstalling a module checks every installed dependent's declared range against the version that would result. The plan dialog shows each dependent with its range and whether it would break.

 The shape is a table of strings on purpose (no inline tables, no flags): optional dependencies are not offered, because a `ref` to a model whose module is not installed cannot work, so a dependency that may be absent would be a promise the registry cannot keep. A module may not depend on itself and may declare at most 20 dependencies.

**Requirement syntax** (the rules of Cargo, so a Rust developer already knows them): `*` any release; `1.2.3` or `^1.2.3` compatible with 1.2.3 (below 2.0.0; for `0.y.z` the minor is the breaking part, so `^0.2` is `>=0.2.0, <0.3.0`); `~1.2.3` patch updates only (`>=1.2.3, <1.3.0`); `>=1.2`, `>1.2`, `<=1.2`, `<1.2`, `=1.2.3`; partial versions and wildcards (`1.*`, `=1.2`); comma-separated comparators are ANDed (`>=0.2, <0.4`). A pre-release such as `0.3.0-beta.1` satisfies a requirement only when that requirement names a pre-release of the same `major.minor.patch`; otherwise only releases match.

**Built-in modules version with the core.** `base`, `product`, `crm`, `sales`, `invoicing`, `connectors`, `mileage` and `platform` have the version of the running core (`GET /api/meta` says which). A requirement on one of them is therefore a requirement on the core: `base = "^0.2"` holds on core 0.2.x and fails on 0.3.0.

#### Compatibility policy

The core follows semantic versioning. While it is below 1.0, a **minor** bump (`0.2` to `0.3`) may break manifests, commands or the API; a **patch** bump does not remove or rename a manifest key, a command or an API field, but it may add optional manifest keys, values of an existing key, functions of the expression language and routes, and may change the text or the status of a refusal where a decision record lists the change as a visible difference and the release notes list it (accepted by the owner, OR-35 h); it may also add API fields and change field descriptions in the MCP and OpenAPI documents (accepted by the owner, OR-35 j); it may also change the generated texts that tell agents what each operation does (the descriptions of the create, update and bulk_create tools, of every delete and of security_event; accepted by the owner, OR-35 k), where a decision record lists the change as a visible difference and the release notes list it (a condition the record applies by analogy to OR-35 h; the owner was not shown it for part (k)); from 1.0 only a major bump may break them. A package therefore writes `requires_core = "^0.2"` (runs on 0.2.x), widens it to `">=0.2, <0.4"` after testing on 0.3, and bumps its own version by the same rule. A package that depends on another package picks a range it has tested, for example `projects = ">=0.3, <1"`, so a breaking release of `projects` (a new major version, or a new minor while it is below 1.0) is caught by the resolver before anything is installed.

Proposed (the version mechanism, a lead decision of 2026-10-28, not an owner ruling except what OR-37 b accepts below; D88 Decision 14, D89 Decision 15; not ratified otherwise): a package that uses a key, value or function added by a patch release writes `requires_core = "^0.2.N"`, N being the patch release that added it; `^0.2` still means 0.2.x for a package that uses none, and the 23 bundled packages keep `^0.2` (OR-35 h). The plan to give model rules, delete rules and field limits (D90) patch numbers of the 0.2 line, and which commit takes which number, rests on the sentence about a patch bump above. The first of them to land is 0.2.1 (tag `v0.2.1-r1`): the field limits `max_length`, `min_length`, `min` and `max` (3.3, D90) need `requires_core = "^0.2.1"`, and the next number is for whichever of D88 and D89 lands next. The owner accepted exactly this for the field limits (OR-37 b, 2026-10-29): the keys are a patch release under OR-35 h, `CORE_VERSION` goes from 0.2.0 to 0.2.1, a package that uses them declares `^0.2.1`, the 23 bundled packages stay `^0.2`, the tag is `v0.2.1-r1`, and the mechanism is a patch per commit that widens the manifest with the tag form `v0.2.N-rM`; no other part of the mechanism was put to him. A write of more than the default length (2,048 characters for `text`, 100,000 for `longtext`) is refused from that release on, in every package; it is a refusal where there was none, which the amendment above does not name, and the owner ruled it (OR-37 a): writes above the default are refused for every existing package and built-in field that declares nothing, and reads and stored rows are never touched. **Open until this branch is merged:** the D88 slice (`rule`, `no_overlap`, `pattern` and date `min`/`max`) has not yet taken its patch number. `CORE_VERSION` is still 0.2.2 and Accounting 0.4.1, Appointments 0.3.2 and Planning 0.3.1 declare `^0.2.2`, so the resolver and the D63 update check call them compatible with a 0.2.2 core that does not have the keys (that core refuses them when it parses them). The fix is one commit at integration, made once for every stream that adds keys: the workspace version, the version pins of `crates/obop` and the e2e specs, the OpenAPI document and the built-in site data go to 0.2.3, and these three packages declare `^0.2.3`.

### 3.2 `[[model]]` (any number)

| Key | Type | Required | Rules |
|---|---|---|---|
| `name` | string | yes | Identifier equal to the module id or starting with `<id>_`; unique in the file; must not already exist in the system. |
| `description` | string | yes | Shown in the gate and the UI. |
| `read_group` | string | yes | `module.role`. Needed for `get`, `list`. |
| `write_group` | string | yes | `module.role`. Needed for `create`, `update`. |
| `field` | array of tables | no | See 3.3. |
| `action` | array of tables | no | See 3.4. |
| `access` | table | no | Row-level access, see 3.9. |
| `rule` | array of tables | no | Proposed (D88; the first slice is built, 2026-11-17): `[[model.rule]]`, up to 8 write rules per model (the no-overlap rule counts as one), each with `key`, `expr`, `message` and `applies` (`touched`, the default, or `always`). The expression reads the record's own fields only; parent paths, `now()` and `applies = "frozen"` are not built. See 3.8. A core that does not have it refuses the key. |
| `no_overlap` | table | no | Proposed (D88 amendment of 2026-11-17, built): `[model.no_overlap]` with `rule` (the key of the refusal and of its label), `key` (the fields two records share to clash, such as `["resource_id", "day"]`), `start` and `end` (two fields of one kind: `number`, `date` or `datetime`), `ignore_states` (options of `state_field`, which is `state` unless named) and an English `message`. A create, an update that changes the key, `start` or `end`, or a move out of an ignored state is refused with `assertion_failed` when the record's `[start, end)` overlaps that of another record with the same key that is not in an ignored state; one booking may end when the next begins. A move between two states that are not ignored (confirmed to done) is never checked, so records that already overlapped before the rule can still be confirmed and completed. A record with an empty key field, start or end takes part in no comparison. The model joins the write lock, so two writes cannot both pass. See 3.8. |
| `history`, `history_reason`, `history_retention_days` | string, string, integer | `full` | Change history of the records (D75), see below. |
| `read_only` | boolean | `false` | Proposed (D103, P2, built): the records are written by the module's publisher and by nobody by hand. Only a principal that holds the `write_group` **by name** may call the generated `create`, `bulk_create`, `update`, `delete`, `bulk_upsert` and `bulk_delete`; `platform.admin` does not count. See below. |

`[[model.field]]` and `[[model.action]]` are written after their model, indented by convention.

**Reserved names (D75).** The platform sets six keys itself on every record it tracks, and keeps some names for its own use, so a package cannot declare them: the install gate refuses a field named `created_at`, `updated_at`, `created_by`, `updated_by`, `row_version`, `sys_backfilled`, `if_version` (the input that makes an update refuse a record that has changed since the client read it) or `id`, and a model named `record_change`, `storage_event`, `storage_index`, `data_guard` or `device` (the devices of mobile apps, a built-in model of the Customize module). The error names the field and a name to use instead: `recorded_at`, `modified_at`, `author`, `last_editor`, `revision`, `estimated`, `expected_version`, `reference`. The same goes for an action called `history` (call it `show_history`), which is the name of the generated command that reads the history of one record. A package that is already installed and declares one of these names keeps working: it is registered again when the server starts, its field stays an ordinary field and its `history` action stays an action (the model then has no generated `history` command), and a rollback to it works, but installing it again or upgrading it to a version that keeps the name is refused until the name is changed (for populated models the upgrade plan proposes a `[[migration]]` with `rename_field` from the installed version, section 7.1. When the proposed destination exists, use **Add suggested migrations to draft** on the upload screen. Review the edited manifest and the new plan before confirming. Save the edited text with your package sources). The exception is a model named `device`: its records would live in the table the devices of mobile apps are in, so a package that already has one is not registered at all, by any route (the load at start, an upgrade, a rollback, the sync with another server process): its commands do not exist, its records are untouched, the Modules page lists it with the reason, and nothing is deleted. Rename the model in a new version of the package, or export its records and uninstall it (a package names its models after its own id, so only a package whose id is `device` can have one).

`history = "none"` turns the change history of the records of a model off. It needs `history_reason`, a sentence that says why the changes need not be kept (a counter, a cache), and the gate refuses it for a model that has a field of class `confidential_hr`, `special_category` or `financial`, or a state field that actions move. `history_retention_days` (at least 1, not with `none`) declares the retention period. Automatic expiry is not enabled. The command layer tracks compatible document models by default. Typed models, command namespaces and legacy conflicts are excluded. History starts with new writes. Use `MODEL.history` with `id` and optional `limit` (1–200, default 50) and `after` (last sequence returned) for newest-first entries. The caller must be able to read the record. Only administrators can read the history of deleted records. Entries identify the actor, operation and time.

`changed` lists the names of changed fields the caller can currently read. History stores old and new values only for stored, non-personal `select`, `bool` and integer `number` fields with `class = "none"`. For all other fields it keeps only the name. The `values` object maps eligible field names to `before` and `after` when available. The command checks current record and field permissions and the current field definition, including the allowed options for a `select`. Agents always receive an empty `values` object.

`read_only = true` (D103, P2) makes the model a read model: the package that owns it fills it from an account that holds the `write_group` by name (a person given the group, or a service account of D102), and the people who use the instance read it. A service account may call `create`, `update`, `bulk_create` and `bulk_upsert`; `delete` and `bulk_delete` need a person's approval, which a service account cannot ask for (D102), so today only a person who holds the group by name removes records of a read-only model. Everyone else is refused every writing command on REST, MCP and the command line, the administrator too: `403` with the code `denied` and a sentence that says the model is read-only. `/api/meta` says `read_only: true` and `can_create`, `can_update`, `can_delete` and the bulk flags false for them, so the back office shows the records with no New, Edit, Delete or Import and says why; the MCP tool list and the CLI help leave the writing commands out. An action of another model whose effect writes the model is refused for a caller who does not hold the group by name, and so is the approval of an agent's call, also of an action whose effect writes the model; the approvals inbox does not offer a plan of one of the model's own writing commands for approval to a person who does not hold the group by name. The gate refuses the key on a model that has an action (a record that actions govern is written by people), on a model that takes public submissions or has a `server_adjust` counter, and when the `write_group` is `platform.admin` or `*` (everybody who administers or signs in holds those, so nobody would be refused). The installer's plan names the read-only models of the package. What it does not stop: an administrator who grants themselves the group (a change of that person's groups, which is logged), and anyone who holds the database credentials. The `write_group` should be a group that only the publisher's account is given.

### 3.3 `[[model.field]]`

| Key | Type | Default | Rules |
|---|---|---|---|
| `name` | string | required | Identifier, unique in the model, never `id` or another reserved name (3.2). |
| `description` | string | required | Not blank (the gate refuses `field has no description`). |
| `class` | string | required | One of `none`, `public_directory`, `internal`, `confidential_hr`, `special_category`, `financial`, `secret`. See section 5. |
| `personal_data` | bool | `false` | `true` if the value is about an identifiable person. Not allowed with `class = "none"`. |
| `group` | string | the model's `read_group` | `module.role`. Principals without it do not see the field. |
| `kind` | string | `text` | `text`, `longtext`, `number`, `money`, `date`, `datetime`, `decimal`, `bool`, `select`, `ref`, `sequence`, `image`, `file`. |
| `precision`, `scale` | integer | none | Only for `decimal`, and then both are required: `precision` is the number of digits in all (1 to 38), `scale` the digits after the point (0 to 12, not above the precision). `precision = 12, scale = 2` holds `-9999999999.99` to `9999999999.99`. |
| `round` | string | none | Only for `decimal`: `half_even`, `half_up` or `down`. On a stored field it is how an import (`bulk_create`, `obop import`) cuts input that has too many fractional digits; without it such input is an error everywhere. `round` cuts fractional digits only: input is still limited to 80 characters and 38 significant digits in all, so a number with more digits than that is refused even on import, whatever the mode. On a computed field it is the rounding of every decimal division and of the result (default `half_even`). |
| `max_length`, `min_length` | integer | `max_length`: 2,048 for `text`, 100,000 for `longtext`; no `min_length` | Only for `text` and `longtext` (D90; the key names are Proposed, the numbers and the core version are ratified by OR-37; needs core 0.2.1, so write `requires_core = "^0.2.1"`). The most and the fewest characters a written value has, counted in Unicode code points and not bytes (`å`, `ä`, `ö` and an emoji count 1 each; nothing is trimmed, so `min_length = 1` refuses `""` and accepts `"   "`). A field that declares no `max_length` has the default of its kind, and a declared one may not exceed 10,000 (`text`) or 1,000,000 (`longtext`); both numbers are ratified (OR-37 a). A value outside the limits is refused with HTTP 400, code `limit_violated`, naming the field and the limit, on `create` and `update` (REST, MCP and the CLI) and on an action's effects (the code is kept through the effect's context). The other writers refuse in their own way: a row of `bulk_create` and of an import is named by its number and carries no code (a 400 only in `all_or_nothing` mode); a record that a connector pushes in is rejected as that one item and the others of the delivery are kept; a public form (`[model.public]`) is rejected as a whole batch, with the text of a direct write and no code, and the public site's contact form and shop checkout show the visitor only "Something went wrong. Please try again.". The sentence says how long or how large the value was only to a person who typed it directly: to an agent, and from an action's effect, it says only what the field takes (`must be at most 100 characters`). A value that is already stored is not checked again on an `update` that leaves it as it is, so lowering a limit does not lock existing records. Neither key makes a field `required`. Not allowed on a computed or numbered field. |
| `min`, `max` | integer, or a string for `decimal` and `date` | none | Only for `number`, `money` (whole numbers, money in minor units), `decimal` (D90; Proposed; core 0.2.1, OR-37 b) and `date` (K45, Proposed, 2026-11-17: a day such as `min = "1900-01-01"`, as a string or a TOML date, checked like the others: a written day outside the bounds is refused with `limit_violated`). The smallest and largest value, both inclusive and exact. For `number` and `money` write a whole number (a TOML integer). For `decimal` write a string, `min = "0.10"`, or a whole number, with at most as many fractional digits as the field's `scale` (fewer are padded: `min = 0` on a `decimal(8, 2)` is `0.00`) and within its `precision`; a TOML float, more fractional digits than the scale and a value beyond the precision are refused. `min` above `max` is refused. Refused values get `limit_violated` as above. |
| `pattern` | string | none, except that a `text` field named `currency` holds a currency code | Only for `text` (K45, Proposed, 2026-11-17). A named format every written value has: `currency_code` (a code on the server's ISO 4217 list, such as `EUR`: three capital letters that name no currency, `ZZZ`, are refused, as they are for the instance currency `OBOP_CURRENCY`; U5; `/api/meta` serves the list as `currencies`, and the back office offers only those codes, U15), `iban` (an IBAN: the country's length and the mod-97 check digits; spaces between groups and lower-case letters are accepted and stored as written), `vat_id` (a VAT number with its two-letter prefix in the shape of its EU member state, VIES; another prefix takes 2 to 13 letters and digits; the number is not looked up) or `email` (an email address: one `@`, something before it, a dot in the domain and no spaces; the address is not looked up and nothing is mailed; needs a core that has it, the release after 0.2.4). The empty text is left to `required`. A value in another format is refused with HTTP 400, code `limit_violated`, and a sentence that says what the field takes and never repeats the value. A `text` field named `currency` holds a currency code without declaring it (the back office shows a currency picker for that field), in packages and built-in modules alike. There is no free regular expression. `/api/meta` and `obop__meta` give the field's format as `pattern` (the declared one, or `currency_code`), and the upgrade plan lists a new, removed or changed format as a `field_limits` change (`pattern iban`; U3). The bundled packages declare `iban` on `accounting_bank_statement_line.counterparty_iban`, `purchase_vendor.iban` and `hr_employee.bank_iban`, `vat_id` on `accounting_se_company.vat_number` (U4), and `email` on `appointments_appointment.attendee_email`, `ecommerce_order.customer_email`, `email_marketing_contact.email`, `email_marketing_campaign.from_email` and `helpdesk_ticket.requester_email`; a value stored before is not re-checked until it is changed. To see such values, the read-only administrator command `module.stored_limits` (`obop call module stored_limits id=purchase`, REST `POST /api/module/stored_limits`, MCP `module__stored_limits`, and Check stored values on the Contents tab of a module in Customize, Modules) lists per field held to a length, a bound or a format the number of records, how many hold a value outside the limits enforced now, and the longest stored text (K46); it reads every record of each model it looks at. |
| `max_bytes` | integer | 5 MiB (`image`), 10 MiB (`file`) | Only for `image` and `file`: the largest upload accepted for the field. |
| `options` | array of strings | none | Only for `select` (then required, non-empty, no blanks, no duplicates). |
| `to` | string | none | Only for `ref` (then required). Model name. |
| `on_delete` | string | `refuse` | Only for `ref`. Proposed (D89), not built: `refuse`, `cascade` or `set_null`, what happens to this record when the record it points at is deleted. A core that does not have D89 refuses the key. |
| `required` | bool | `false` | Must be present and non-null on create; cannot be set to null on update. One exception, a field of the kind `json`: a JSON `null` is a value of its own there (as `jsonb 'null'` is for a `NOT NULL` column), so a required `json` field accepts it on create and update; an absent key is still refused (OR-47, 2026-12-04). |
| `computed` | string | none | An expression (3.8). The field is computed when the record is read and is read-only; `text`, `number`, `money`, `bool`, `decimal` or `datetime` only; not `required` or `unique`. |
| `unique` | bool | `false` | No two records of the model may have the same non-empty value. |
| `unique_with` | array of field names | `[]` | With `unique`: the value need only be unique among records equal in these fields (at most 4). |
| `format`, `assign_on`, `gapless`, `reset` | | | Only for `kind = "sequence"`, see below. |
| `shows_option_of` | string `"model.field"` | none | Only for `text` and `longtext` (D52 amendment). A select field with options, in this package, in a built-in module or in a module this one depends on (`obop modules check` and the marketplace require the dependency; a live install accepts any registered model, as it does for a `ref`). The back office draws the value of this field, when it equals an option of that select, with the option's label in the person's language; any other value is drawn as stored. Display only; see below. |
| `when` | string (expression) | none | Only with `shows_option_of`: the label shows only while this condition holds on the same record, because the same field may also hold free notes. A true/false expression over the fields of this model, in the part of the expression language the browser evaluates (3.8). |

`kind = "sequence"` is a text field numbered by the system (read-only, unique, never `required`): `format` is required, for example `"INV-{year}-{seq:05}"` (letters, digits and `- _ / . # space`, exactly one `{seq}` or `{seq:N}` with N from 1 to 12 for zero padding, optional `{year}` and `{month}`); `assign_on` names the action that numbers the record (default: numbered when it is created); `gapless = true` forbids deleting a record that holds a number; `reset` is `never` (default), `year` or `month` and needs `{year}` (and `{month}`) in the format. The counter is kept in a `sequence_counter` record per model, field and period and is committed in the same transaction as the record, so a failed action uses no number.

**A text field that shows the label of an option (`shows_option_of`, D52 amendment).** Text written by an effect or by a client often holds a key that a select field also defines: the status written into a history entry, the role copied into a snapshot line. The key cannot change (other clients read it) and a label table on a text field is refused, so a person would read the stored word. Declare where the key comes from and the back office draws its label instead:

```toml
[[model]]
name = "desk_case"
# ...
  [[model.field]]
  name = "status"
  description = "Where the case stands"
  class = "none"
  kind = "select"
  options = ["open", "in_progress", "closed"]

  [[model.action]]
  name = "start"
  description = "Start working on the case"
  field = "status"
  from = "open"
  to = "in_progress"

    [[model.action.effect]]
    kind = "create"
    model = "desk_entry"
    map = { case_id = "$self.id", kind = "status", text = "$self.status" }

[[model]]
name = "desk_entry"
# ...
  [[model.field]]
  name = "kind"
  description = "status for a change of status, note for a free note"
  class = "none"

  [[model.field]]
  name = "text"
  description = "The status written by the action, or a free note"
  class = "none"
  kind = "longtext"
  shows_option_of = "desk_case.status"     # the select whose option labels to use
  when = 'kind == "status"'                # only on a line that holds a status

[labels.sv.model.desk_case.field.status.options]   # the labels are those of the select, nothing new
in_progress = "Pågår"
closed = "Avslutad"
```

A history entry whose `text` is `in_progress` and whose `kind` is `status` reads "Pågår" to a person whose language is Swedish, and `In progress` to one whose language has no label for it (the lookup is that of the select itself: the package's `option_labels` in the active language, then the client table of the built-in modules, then the key written as words). The API still returns `in_progress`. A line whose `kind` is `note` and whose text reads `closed` is a free note: the condition is false, so it is shown as written, and so is any value that is not an option.

- **Only the display changes.** The stored value, `create` and `update`, filters (`text eq "in_progress"` matches, `text eq "Pågår"` does not), sorting, grouping keys, REST, MCP, the command line, import, the text of an edit input and the field's own column in a CSV export are those of any text field. The back office draws the label in list cells, kanban cards and the record panel of a person who cannot edit it, and wherever it names a record by this field. A record is named by its first required `text` field, else a numbered text field, else its first `text` or `longtext` field, so a field that shows an option names the records of its model by the label: panel and card titles, calendar chips, dashboard record lists, delete dialogs, and the cell, picker and CSV column of a `ref` that points at such a record (a ref column already exports the name of the record, not its id, so it exports the label and sorts by it; the name is the same in every place). It does not draw it in an edit input (the panel of a person who may edit shows the stored text), nor in the public shop, the forum or the status page, which are server-rendered.
- **The label is the select's.** There is no new language data: a package translates the options of the select (3.7) and every text field that names it follows. A label table on the text field itself stays refused (`labels.sv.model.desk_entry.field.text.options: text is not a select field`). Where the select lives in another module, the person must be able to see it (its model and field group are in `/api/meta` for them); otherwise the value is drawn as stored.
- **The condition is evaluated in the browser**, on the record being drawn, because the API must not change. It is an expression of 3.8 over the fields of the same model, true/false, and only the part of the language that the browser implements is allowed: fields of the record (every kind except `decimal` and `datetime`: `text`, `longtext`, `select`, `ref`, `date`, `bool`, `number`, `money`, `sequence`, `image` and `file`, also computed ones; a sequence, an image and a file are text in a row), text in double quotes, whole numbers up to 9007199254740991, `true` and `false`, `==`, `!=`, `<`, `<=`, `>`, `>=`, `&&`, `||`, `!`, parentheses and `is_set(field)`. Arithmetic, a minus sign, decimals and instants (so no `decimal` or `datetime` field), `if`, `concat` and aggregates are refused by the install gate with a message that says so. The meaning is that of 3.8 (an empty value is `0` against a number, `""` against text and false as a condition; text compares by code point; `&&` and `||` stop early; `!` binds looser than a comparison, so `!a == b` is `!(a == b)`; a condition holds when it is exactly `true`). One limit: a `number` or `money` value above 9007199254740991 reaches the browser as a JSON number, which is a double, so it is right against a literal but two such values compared with each other (`n == amount`) can differ from the server's exact answer. The server's evaluator and the browser's read one file of test cases, `web/apps/backoffice/src/displayCondition.fixtures.json`, so they cannot drift apart. The cases pin the lexing, the precedence, the empty values and the kinds above; they cannot pin that limit, which the server and the browser read differently by construction. A browser that does not understand a condition (a newer server) draws the stored text.
- **A condition may read only fields of the same group** as the text field (`group`), or the label would show whether a value that the reader may not see holds, and no field of class `secret`, which the browser is never sent (the condition would see it empty).
- **The attribute is in `/api/meta`** on the text field as `shows_option_of` (`"desk_case.status"`) and, when there is a condition, `shows_option_when` (the expression as written; in the manifest the key is `when`). A field without the attribute has neither, and so does a field whose select the caller may not see (it cannot list that model or does not hold the select's group, K27): the browser then draws the stored text. MCP tool schemas say in the field's description that it may hold an option key, under the same rule. A client of the API that wants the label reads `option_labels` of the select. **When the select goes away.** The plan of an upgrade of the module that declares the select (or a model a `ref` points at) names, as a warning, each installed package whose `shows_option_of` or `ref` would lose its target; uninstalling such a module is refused while an installed package points into it, also one that does not declare it as a dependency (K27).
- **Upgrading and removing.** The attribute is replaced with the rest of the field by an upgrade and restored by a rollback; it needs no `[[migration]]`. The target is a reference like a `ref`'s: another module's select needs that module in `[module.dependencies]`. `obop modules check` and the marketplace refuse a package that does not declare it; a live install accepts any registered model (as for a `ref`), so declare it: with the dependency declared, `module.uninstall` of that module is blocked as for any dependency. Nothing re-checks an installed package when the module it points into changes (an upgrade-time re-check of dependents is not delivered, docs/ISSUES.md K27). The package keeps working and a value is drawn as stored when the select, the option or the module is gone; but the next install or upgrade of the package is refused (`T has no field F`, or `refers to model T, which no dependency of P provides`) until the attribute is dropped or points at something that exists. A removed option alone is not refused: the value is then simply not an option.

### 3.4 `[[model.action]]`

| Key | Type | Default | Rules |
|---|---|---|---|
| `name` | string | required | Identifier; not `get`, `list`, `search`, `create`, `bulk_create`, `update`, `delete`, `bulk_upsert`, `bulk_delete` or `history`; unique within the model (a duplicate is refused). The command id is `<model>.<name>`. |
| `description` | string | required | Not blank. |
| `field` | string | required | A `select` field declared in the same model; any select field, not only `state` (the UI draws `state` as the status bar and kanban, other selects are governed the same way). That field becomes *governed* (section 6.1). |
| `from` | string | none | The value the field must have now; one of the options. Without `from` the action works from any value; the bundled packages always set it. Must differ from `to`. |
| `to` | string | required | The value to set; one of the options. |
| `group` | string | the model's `write_group` | `module.role`. |
| `approval` | bool | `false` | Agents may only propose it (D18). A person decides the proposal on the back office's Approvals page (D97): the filled button names the act, so a good `label` and `ui.confirm` help the person who reads it. |
| `assert` | array | `[]` | Conditions that must hold before the action runs, each an expression (3.8) as a string, or `{ expr = "...", message = "..." }`, with an optional `key = "..."` that a label table can translate the message by (3.8). At most 8. |
| `effect` | array of tables | `[]` | What the action does besides moving the state, `[[model.action.effect]]` (3.8). At most 12. |

**Describing a package.** `obop modules describe [FILE...] [--json]` prints what a package declares, read from the same registry metadata the install gate builds (no database, no token): per package the id, version and `requires_core`; per model the description, read and write groups, the governed state field and its actions (with `from`, `to`, group and whether a human approves); per field the kind, select options, `ref` target (`to`), data class, personal-data flag, required, unique (and `unique_with`), decimal `precision`/`scale`/`round`, limits (`min_length`, `max_length`, `min`, `max`), the expression of a computed field and the sequence the engine assigns. With no FILE it describes every bundled package. `--json` prints `{"schema_version": 1, "packages": [...]}`; the shape is documented in the doc comment of `crates/kernel/obop-pkg-manifest/src/describe.rs`, keys are never removed or renamed within a version, and absent facts are `null` or `[]`. A file that does not parse or pass the gate is an error (exit status 1, message on stderr). Like `modules check FILE` it is an offline CLI command with no REST or MCP counterpart: it reads files, not records.

### 3.5 Validation errors you can hit

Parse and gate errors (from `obop modules install`, the Customize upload or `module.install`), and how to fix them:

| Message contains | Cause and fix |
|---|---|
| `invalid obop.toml: ...` | Not valid TOML, a missing required key, a value of the wrong type (for example `required = "yes"`), or an unknown key. Read the line and column in the message. |
| `manifest is larger than 256 KiB` | Split the module. |
| `module id "X" must be lowercase letters, digits and _, starting with a letter` | Fix the id. |
| `version must look like 1.2.3` | Three dot-separated numbers without leading zeros; a pre-release may follow (`1.2.3-beta.1`). |
| `summary must be one line of at most 140 characters` | Shorten it; no line breaks. |
| `author is longer than 100 characters` / `authors takes at most 10 names of 1 to 100 characters` | Shorten the names or list fewer. |
| `license: "X" is not a known SPDX licence identifier (...)` / `license: ...` | Use an SPDX identifier or expression (`Apache-2.0`, `MIT OR Apache-2.0`), `LicenseRef-<name>` for your own terms, `proprietary` or `UNLICENSED`. The check is case-insensitive for identifiers but `AND`, `OR` and `WITH` are upper case. |
| `homepage must be an https:// URL (got "...")` (also `repository`, `documentation`, `support`) | Use https; other schemes and plain http are refused. |
| `keyword "X" must be unique, 2 to 24 lowercase letters, digits or -` / `keywords takes at most 10 entries` | Fix or drop the keyword. |
| `unknown category "X" (use finance, sales, ...)` / `categories takes at most 3 entries` / `category "X" is listed twice` | Pick from the fixed list. |
| `icon "X" must be a lowercase icon name such as "project"` | Letters, digits and `-`, starting with a letter. |
| `maturity must be one of stable, beta, experimental (got "X")` | Use one of the three. |
| `requires_core: "X" is not a version requirement (...); examples: "*", "^0.2", ">=0.2, <0.4"` | Fix the requirement; separate comparators with commas. |
| `requires_core is required: ...` | Add the core versions the module runs on, for example `requires_core = "^0.2"`. |
| `[module.dependencies] X: the version range is empty` / `matches no version` | Write the range of X you support, for example `X = ">=0.1, <1"`. |
| `depends = [...] is no longer accepted` | Move each entry to `[module.dependencies]` with a range. |
| `X depends on itself` | Remove the entry. |
| `[module.dependencies]: "X" is not a module id` / `[module.dependencies] X: ...` | A requirement is a string such as `">=0.2, <1"`; an inline table (`{ version = ..., optional = true }`) is a parse error. |
| `a module may declare at most 20 dependencies` | Split the module. |
| `module needs a name and a description` | Fill them in. |
| `declarative packages run no code and may not declare network destinations` | Remove `network_destinations`. |
| `package is too large` | More than 50 models or 200 fields. |
| `model "X" must be "<id>" or start with "<id>_"` | Rename the model so it carries the module id as prefix. |
| `model X is declared twice` | Duplicate model name. |
| `permission group "X" must look like module.role` | Two identifiers joined by a dot, for example `assets.user`. |
| `M.F: bad or repeated field name` | Not an identifier, named `id`, or declared twice. |
| `M.F: unknown data class "X"` | Use one of the seven classes. |
| `M.F: unknown kind "X" (use text, longtext, number, money, date, datetime, decimal, bool, select, ref, sequence, image or file)` | Floats do not exist; use `number` (integer), `money` (integer minor units) or `decimal` (exact, with `precision` and `scale`). |
| `M.F: options are only valid for kind "select"` / `` `to` is only valid for kind "ref" `` | Remove the stray key or fix the kind. |
| `M.F: a select needs options` / `select options must be non-empty and unique` | Give at least one option; no blanks or duplicates. |
| `M.F: a ref needs `to`, the target model` | Add `to`. |
| `M.F: `to` "X" is not a model name` | Target must be an identifier. |
| `M.F: `to` names "X", which this package does not declare` | A ref to a model that starts with your own id must be one of your models. |
| Proposed (D90): `M.F: `max_length` must be at least 1` / `` `min_length` must be at least 1 ... `` / `` `max_length` N is above the largest a text field may declare, 10000 `` | A length limit of 0 limits nothing or allows nothing, and no field may declare more than the cap of its kind (10,000 for `text`, 1,000,000 for `longtext`). Use `longtext` for a longer text. |
| Proposed (D90): `M.F: `min_length` N is above `max_length` M, so no value fits` / `` `min_length` N is above the default maximum ... declare a `max_length` of at least N `` / `` `min_length` N is above 10000, the most a text field can hold; use a longtext field for more `` / `` `min` X is above `max` Y, so no value fits `` | Fix the pair so that at least one value fits, or use a `longtext` field when more room is needed. |
| Proposed (D90): `M.F: `max_length` and `min_length` are only valid for kind "text" or "longtext"` / `` `min` and `max` are only valid for kind "number", "money", "decimal" or "date" `` / `` `pattern` is only valid for kind "text" `` / `` `pattern` "x" is not a known format `` / `` a computed or numbered field is never written, so it takes no limits `` | Put the key on a field of the right kind, or remove it. |
| Proposed (D90): `M.F: `min` must be a whole number (a TOML integer without quotes) for kind "number"` / `` `max` of a decimal field must be written as a string such as "0.10": a TOML float is not exact `` / `` `max` "1.234" is not a decimal that fits decimal(10, 2) with at most 2 digits after the point `` | Write a bound of a `number` or `money` as a whole number, and a bound of a `decimal` as a string (or a whole number) with at most the field's `scale` fractional digits: `max = "9.99"`. |
| Proposed (D88): `M: rule "K": ...`, `MODULE.M.rule: rule "K": ...` or `MODULE.M.rule: no_overlap "K": ...` | A model rule that does not parse, is not true/false, has a malformed or repeated key, reads child records, or reads a field that a rule may not read (computed, numbered, an image or file, the state that actions move, or personal, secret, sensitive or unclassified data; the key of a no-overlap rule may be personal data); a no-overlap rule whose `start` and `end` are not two number, date or datetime fields of one kind, or whose `ignore_states` are not options of `state_field`; a rule on a model that takes public submissions. Read the message. |
| Proposed (D89), not built: `M.F: on_delete is only valid for kind "ref"` or `on_delete must be refuse, cascade or set_null` | Put `on_delete` on a ref field only, with one of the three values; `set_null` is refused on a `required` field. |
| `M: bad action name "X"` | Not an identifier, or one of `get`, `list`, `search`, `create`, `bulk_create`, `update`, `delete`, `bulk_upsert`, `bulk_delete`, `history`. For `bulk_upsert` and `bulk_delete` (D103) the message adds the name to use (`upsert_many`, `delete_many`) and a package that is installed already keeps its action, as for `history`. For `history` the message adds a hint: it is the generated command that reads the change history of a record, call the action `show_history` instead (a package that is already installed with an action of that name keeps it). |
| `M: action "X" is declared twice` | Two actions of one model share a name; use distinct names (two ways to one state need two names). |
| `M.A: acts on undeclared field "X"` | `field` must name a field of the same model. |
| `M.A: acts on F, which is a text field; an action moves a select field between its options` | Make the field `kind = "select"` with `options`. |
| `M.A: "V" is not one of the options of F (...)` | `from` or `to` is not in the select's options. |
| `M.A: `from` and `to` are both "V"; an action must change the state` | An action that changes nothing is refused. |
| `M.F: computed: ...` / `computed `E` is a number, but the field is text` | The expression does not parse or its type is not the field's. |
| `M.F: `shows_option_of` is only valid for kind "text" or "longtext"` / `shows_option_of is for a text or longtext field, not K` | Only a text or longtext field can show an option's label (3.3). |
| `M.F: shows_option_of "X" must look like model.field` | Write the model and the select field it takes labels from, for example `"desk_case.status"`. |
| `M.F: `when` is only valid together with `shows_option_of`` | Add `shows_option_of`, or drop `when`. |
| `M.F: `shows_option_of` names model T, which this package does not declare` | A model that starts with your own id must be one of your models. |
| `shows_option_of T.F: T has no field F` / `that is a K field; it must be a select field` / `the select field has no options to take a label from` | The target must be a select field with options. |
| `shows_option_of T.F: there is no model T; a model of another module needs that module in depends` | `obop modules check` and the marketplace find only the models of the package, its dependencies and the built-in modules: add the module that declares `T` to `[module.dependencies]`. |
| `when `E`: ... cannot be used in a condition the browser evaluates; it may use ...` / `when `E`: F is a decimal number, which cannot be read ...` | The condition leaves the part of the language the browser evaluates (3.3). Rewrite it with comparisons, `&&`, `!` and `is_set`, or with the list in 3.3. |
| `when `E` is a number; it must be a comparison or other true/false expression` / `when `E`: M has no field `F`` | The condition must be true/false over fields of the model of the text field. |
| `when `E` reads M.F, which only g may read; give this field `group = "g"`` | The condition reads a field of another permission group. |
| `when `E` reads M.F, which has class secret; the browser is never sent a secret field` | A field of class `secret` is never sent to a person, so the condition would see it empty: read another field. |
| `computed `E` reads M.F (class C); the field must have class ...` / `give the computed field `group = "g"`` | A value computed from protected data is protected too: same group, same or stricter class, personal data if an input is. |
| `computed fields depend on each other in a cycle: a -> b -> a` | Remove the loop. |
| `M.F: format: ...` / `reset = "year" needs {year} in the format` / `assign_on: X is not an action of the model` | Fix the sequence. |
| `M.F: unique_with: no field X` / `a computed field cannot be unique` | Fix the constraint. |
| `M.A: assert "E": ...` / `assertion `E` is a number; it must be a comparison` | Assertions are true/false expressions over fields of the model and its children. |
| `M.A: assert "E": the key "K" must be 1 to 40 lowercase letters or underscores` / `the key "K" is used twice in the action` | An assertion `key` is `[a-z_]{1,40}` and names one assertion of its action (3.8). |
| `labels.<lang>.model.M.action.A.assert.K: M.A has no assertion with a message and the key "K"` | The key in the label table is a typo, or the assertion has no `message` to translate (3.8). |
| `M.A effect N: ...` (`has no field`, `is required, so the effect must set it`, `must be an integer; that value does not fit`, `is a governed state field; use a set_state effect`, `for_each: ...`, `no earlier create effect is named X`, `has no action X`) | See 3.8. |
| `effects form a cycle: a.x -> b.y -> a.x` / `more than 4 deep` | `set_state` effects may not loop. |
| `X refers to model T, which no dependency of P provides` (for an effect on T) | Add the module that declares T to the dependencies. |
| `access.own: no field F` / `must be a stored text or ref field` / `access.via: F is a cycle` / `[model.access] declares no rule` | See 3.9. |
| `...: personal data cannot be classed `none`` | The D41 gate: choose a real class for a field with `personal_data = true`. |
| `...: field has no description` / `command has no description` / `model has no description` | Descriptions are mandatory (they are what agents and the UI show). |

Install-time errors:

| Message | Cause and fix |
|---|---|
| `X needs Y R, which is not installed and not offered by the marketplace` | Nothing provides `Y`: fix the id, or install a package that is. Dependencies the marketplace offers are installed for you. |
| `X needs Y R, but the marketplace offers Y V` | The marketplace's version of `Y` does not satisfy `R`: loosen `R` or publish a fitting `Y`. |
| `X V needs core R, you run C` | The package says it needs another core than the one running; nothing is installed. Use a package version for this core or upgrade the instance. |
| `X needs Y R, a built-in module that versions with the core; you run core C` | Built-ins version with the core, so the requirement is a core requirement. |
| `dependency cycle: a -> b -> a` | Two packages need each other: remove one edge. |
| `Y V is installed but X needs ...` / `... which does not satisfy: ...` | An installed dependency is too old (or new) and the marketplace has nothing that fits. |
| `upgrading Y to V would break X, which needs Y R: upgrade X first, or upgrade every module together (Upgrade all, module.upgrade_all)` | An installed module needs a `Y` that `V` is not. Upgrade `X` first, run Upgrade all (which takes them in dependency order), or choose another version. |
| `X V is already installed` / `... would be a downgrade, which is refused` | Raise `version`; an installed module is never moved to an older or the same version. |
| `X is a built-in module` / `X is a built-in module and is part of the core` | Your id clashes with `base`, `product`, `crm`, `sales`, `invoicing`, `connectors`, `mileage` or `platform`. |
| `model X already exists` | Another module owns a model of that name. |
| `M.F refers to model T, which no dependency of X provides` / `M.F shows_option_of refers to model T, which no dependency of X provides` | A `ref` or a `shows_option_of` into another package or built-in: add the module that declares `T` to the dependencies. |
| `marketplace package X: license is required for marketplace and bundled packages ...` | A catalogue package must declare `license` and `requires_core`. |
| `X: ...; the N step(s) before it were rolled back and nothing was installed` | A step of a multi-module install failed; the earlier steps were undone. |
| `required dependencies cannot be skipped ...` | `without_dependencies` may only be false. |
| `X is required by Y (and, through them, Z); uninstall those first` | On uninstall: remove the dependents first. |

### 3.6 `[model.public]`: what visitors may see and send (D50)

Optional, one per model, written right after the `[[model]]` keys. Without it nothing of the model is public. Needs the instance to run with `--public-site` (docs/STOREFRONT.md); the declaration itself is checked on every install.

| Key | Type | Rules |
|---|---|---|
| `read` | bool | Anonymous visitors may read records. Needs `published_field` and `fields`. |
| `published_field` | string | A `bool` field (public when true) or a `select` (public when it equals `published_value`). Records that are not public do not exist for visitors. |
| `published_value` | string | Only with a `select` `published_field`: the public option, for example `published`. Using the workflow state keeps the approval on `publish` in charge of what is public. |
| `gone_value` | string | Optional, a `select` option meaning "was public, retired" (for example `archived`): answered with 410 instead of 404. |
| `fields` | array | The only fields a public read returns. Each must be class `none` or `public_directory`, not personal data, and not restricted to a stricter `group`. A `ref` is shown as the public fields of the target only if the target model is public-read and that record is published. |
| `order_by`, `order_dir` | string | Sort of public lists; `asc` (default) or `desc`. |
| `submit` | bool | Visitors may create records. Needs `submit_fields` and `rate_limit_per_hour`. |
| `submit_fields` | array | The only fields a visitor may set. Class may be `none`, `public_directory` or `internal` (an order email is fine); never a governed state field. They are never readable publicly unless also in `fields`. `required` is still enforced. A `ref` must point at a published record of a public-read model. |
| `rate_limit_per_hour` | number | Submissions per source and hour (50 times that across all sources). |
| `receipt_token_field` | string | A `text` field of class `secret` holding an unguessable token; whoever holds it may read that one record back through `receipt_fields` (an order confirmation). Nobody can read the token itself. |
| `receipt_parent` | string | On a child model: a `ref` to the model that has a token; the record is shown with its parent (order lines). |
| `receipt_fields` | array | What the receipt shows; may include personal data the submitter gave, never `confidential_hr`, `special_category`, `financial` or `secret`. |

Errors: `M.F: only fields of class none or public_directory can be public`, `M.F: personal data can never be public`, `M.public: read = true needs published_field, so only published records are public`, `M.F: a governed state field cannot be submitted; it starts at its first option`, `M.F: a public form cannot collect class C data`.

### 3.7 `[labels.<lang>...]`: translations (D52)

English is the manifest itself. Every other language is an optional set of `[labels.<lang>]` tables in the same document, so one text installs, upgrades, is stored and served as one unit. A package without them works exactly as before.

```toml
[labels.de.module]
name = "Fuhrpark"                        # app name (launcher, sidebar, palette)
description = "Fahrzeuge, Fahrer und Wartungshistorie."

[labels.de.model.fleet_vehicle]
name = "Fahrzeug"                        # the record type, singular, nominative
description = "Ein Fahrzeug des Unternehmens"

[labels.de.model.fleet_vehicle.field.plate]
label = "Kennzeichen"                    # column header, form label, filter and group-by name
description = "Amtliches Kennzeichen"    # tooltip

[labels.de.model.fleet_vehicle.field.fuel.options]   # select options: value = label
petrol = "Benzin"
electric = "Elektro"

[labels.de.model.fleet_vehicle.action.dispatch]
label = "In Betrieb nehmen"              # button
description = "Ein verfügbares Fahrzeug in Betrieb nehmen"
```

| Table | Keys | Shown as |
|---|---|---|
| `labels.<lang>.module` | `name`, `description` | app name; module description in Customize |
| `labels.<lang>.model.<model>` | `name`, `description` | sidebar entry, titles, "New ..." |
| `labels.<lang>.model.<model>.field.<field>` | `label`, `description` | column and form label; tooltip |
| `labels.<lang>.model.<model>.field.<field>.options` | `<option> = "label"` | select values, badges, status bar, filters, groups |
| `labels.<lang>.model.<model>.action.<action>` | `label`, `description`, `confirm`, `done` | action button; tooltip; `confirm` and `done` (R17, PROPOSED; a core 0.2.2 build refuses them): the question before the action runs and the note after it, allowed only where the action declares `ui.confirm` or `ui.done`; in `/api/meta` as `ui.confirm_labels` and `ui.done_labels`; `obop modules check --complete` asks for them |
| `labels.<lang>.model.<model>.action.<action>.assert.<key>` | `message` | the refusal of the assertion with that `key`, in a REST answer (3.8) |
| `labels.<lang>.model.<model>.guard` | `message` | PROPOSED (D77, added on this branch; a core 0.2.2 build refuses a label document that has it, docs/ISSUES.md Q15): the lock banner of a record the guard freezes (3.11); in `/api/meta` as `guard.message_labels`. Only a model whose guard has a `message` takes it |
| `labels.<lang>.model.<model>.filter.<key>` | `label` | PROPOSED (U10, 2026-11-17; a core 0.2.2 build refuses a label document that has it, like the guard table): the label of a filter the package declares in `[[model.ui.filter]]`, in the control panel and the sidebar; `key` is the English label in lower case with `_` for each run of other characters (`Not refused` is `not_refused`), and a key that names no declared filter refuses the document. In `/api/meta` as `labels` beside each filter's `label`. `obop modules check --complete` asks for it (U68) and `obop modules labels` templates it; an untranslated filter shows its English label. hr 0.5.0 translates its filters, and since 2026-11-20 every bundled package has its filters in the six languages (machine-drafted), each that gained them at a patch version that `module.upgrade_all` brings; Sign gets them with its next version. |
| `labels.<lang>.model.<model>.section.<key>` | `label` | PROPOSED (R17, 2026-11-18; a core 0.2.2 build refuses it): the label of a form section the package declares in `[[model.ui.section]]`; `key` is made from the English label as for a filter (`Resource and time` is `resource_and_time`), and a key that names no declared section refuses the document. In `/api/meta` as `labels` beside each section's `label`. `obop modules check --complete` asks for it. Every bundled package and built-in module has its sections, confirms and done notes in the six languages (machine-drafted); the labels travel with the installed version, so each bundled package that gained them got a patch version (2026-11-18) that `module.upgrade_all` brings to an existing instance; Sign gets them with its next version, and the built-in modules show them at once. |

- **Label versus description.** A label is the short name (at most 80 characters) a person scans: a column header, a button. A description is a sentence (at most 400) that explains it. English has no `label`: the interface derives it from the technical name (`odometer_km` is "Odometer km"); a `[labels.en...]` table overrides that when the derived English reads badly ("Odometer (km)").
- **Language codes** are two or three lowercase letters with an optional region: `de`, `fi`, `pt-BR`. The seven the interface ships are en, de, fr, pl, fi, sv, es. Anything else matching the pattern is stored and delivered; the client uses it when the active language is that code, or its base language.
- **Every key must name something that exists**: a model of the package, one of its fields, an option of that select field, an action. A typo is a refused install, not an ignored line (`labels.de.model.fleet_vehicle.field.platte: fleet_vehicle has no field "platte"`). An unknown table or key name is refused by the schema. Option keys are the stored values and stay English. Only a select field has option labels: a table on a text field is refused (`field.text.options: text is not a select field`); to show the option label of a select in a text field that holds its keys, name the select in `shows_option_of` (3.3) and translate the select once.
- **Values** are plain text: not empty, no leading or trailing spaces, one line, no control characters, no placeholders or markup (`{ } < >`), at most 80 characters (400 for descriptions and for the message of an assertion). They count toward the 256 KiB limit of the whole document.
- **Partial translations are fine.** Missing entries fall back (below). The bundled packages are complete in six languages, which a test enforces.
- **Permission group names** are not translatable (they are identifiers).

**Keeping the translations in a separate file.** The format is plain TOML, so the labels can live next to the manifest and be concatenated. For `assets.toml`, `obop modules check|install assets.toml` appends `assets.labels.toml` and every `labels/<lang>/assets.toml` found beside it. To publish one document, concatenate yourself: `cat assets.toml assets.labels.toml > dist/assets.toml`. A marketplace serves the combined document at `packages/<id>.toml`; the bundled catalogue does this at build time from `packages/<id>.toml` and `packages/labels/<lang>/<id>.toml`. A labels-only file can be checked on its own: `obop modules check packages/labels/de/fleet.toml`.

**How to translate your own module.**

```sh
obop modules labels assets.toml de > assets.labels.toml   # every text, English values, ready to fill in
$EDITOR assets.labels.toml                                # replace the values, keep the table headers
obop modules check --complete assets.labels.toml          # none missing, none left in English
obop modules install assets.toml                          # installs the manifest with its labels
```

`obop modules labels TARGET LANG` accepts a package file, a bundled package id (`fleet`) or a built-in module id (`crm`). `--complete` is for authors who want every text translated; without it a partial file passes. Words that are legitimately the same in your language (SKU, Hybrid) belong in `labels/identical.json` next to the language folders.

**How the lookup and fallback work.** `GET /api/meta` carries, per module, model, field and action, `labels` (`{lang: text}`) and `descriptions`, and per select field `option_labels` (`{option: {lang: text}}`), each key present only when something is translated. The client picks `labels[lang]`, then `labels[base language]` (`de` for `de-AT`), then its own table for the built-in modules, then the humanised English name; descriptions fall back to the English `description`. The English `name` and `description` fields never change, and neither do commands, MCP tool names, the CLI, stored values or error messages, with one exception: the message of an assertion that has a `key` is translated in a REST answer (3.8). Upgrading replaces the labels with those of the new document; uninstalling removes them. An instance that installed a bundled package before it carried translations receives the bundled labels for the same version when it starts.

**Proposed (D88), built.** The message of a model rule and of a no-overlap rule is translated in one more slot, `[labels.<lang>.model.<m>.rule.<key>] message = "..."`, with the value rules of a label and the limit of 400 characters; `obop modules labels` templates it and `obop modules check --complete` requires it. A REST refusal in that language carries the translated message; MCP and the CLI get the English one.

### 3.8 Expressions, assertions and effects (D56, D57)

**The expression language** is used by `computed`, `assert` and `when` (of an effect, and of a field's `shows_option_of`, 3.3, which the browser evaluates and which therefore may use only a part of it). It has integers, exact decimals (`0.25`, `12.50`: digits, a point, digits), text in double quotes (`\"` and `\\` escapes only), `true`, `false`; the fields of the record by name; `+ - * /` on integers (money and number fields; no floats exist: `/` rounds half away from zero, so `5 / 2` is 3 and `-5 / 2` is -3, and `a * b / 10000` is how a basis-point rate is applied); `== != < <= > >=` on two values of one type; `&&`, `||`, `!`; `if(condition, then, else)`; `concat(a, b, ...)` (numbers and booleans are written out); `is_set(field)`; `now()`, only in an action's `assert` (see below). An empty (null) value is `0` in arithmetic, `""` as text and false as a condition. Dividing by zero or leaving 64 bits is an error (a computed field then reads as empty; an assertion fails). **Decimals** (D72): a `decimal` field and a decimal literal are exact numbers; a whole number mixed with a decimal becomes a decimal, so `qty * 0.25` and `rate > 1` work and `0.1 + 0.2 == 0.3` is true. `+`, `-` and `*` lose nothing (the scale of a sum is the larger of the two, of a product their sum; going beyond 38 digits is an error) and comparison is numeric. `/` of decimals is the one operation that must cut digits: its result has the scale of the computed field being evaluated (12 in an assertion) and is rounded once with that field's `round` (default `half_even`), so `(a / b) * c` rounds `a / b` first; and the value of a computed `decimal` field is rounded to the field's scale the same way. A computed `number` or `money` field cannot take a decimal expression (the type check says so): make it a `decimal`. `sum`, `min` and `max` over a decimal child field are exact decimals. An instant (a `datetime` field) compares with an instant, or with a text literal that is a valid RFC 3339 instant (`signed_at < "2026-01-01T00:00:00Z"`); an empty one is before everything; there is no arithmetic on instants and a date never compares with an instant. Aggregates look at the child records: `sum(lines.amount)`, `min(...)`, `max(...)` (empty when there are no children) and `count(lines)`, optionally `where <condition on the child>`: `count(tasks where state == "done") * 100 / count(tasks)`. The child is named by its model, or by the part of the model name after this model's name, singular or plural (`lines` in `accounting_move` is `accounting_move_line`); it must have a `ref` to this model, and `lines[move_id]` picks the ref when there are several. At most 400 characters, 80 parts, 12 levels. Types are checked when the package is parsed and installed.

**Computed fields** (`computed = "sum(lines.amount)"`) are evaluated when a record is read, from the current children, and are in `get`, `list`, `search` and every write response. They can be filtered and sorted on, may read other computed fields, are not stored, cannot be written (sending the current value back in an update is accepted, anything else is refused: `order.total is computed and read-only`), and are marked `computed: true` in `/api/meta`. Computing on read instead of keeping a cached value costs a look at the children per read (one indexed lookup for a record, one grouped scan for a list) and cannot drift. They are as protected as their inputs (3.5). Date arithmetic does not exist; `inventory_item.quantity` stays a stored number kept by `adjust` effects.

**Assertions** are checked on the record as it is, before anything is written; the failure is the message followed by `(assertion <expression> failed)`, or `assertion failed: <expression>` when there is no message, and the call answers 400 and changes nothing. Every assertion of the action is checked, and when several fail the refusal names each of them in declaration order, their texts joined by `; ` (the `message` of the body joins the authors' messages as sentences, and `assert_key` is the key of the first that has one); an assertion that cannot be evaluated after another one failed is left out, because it most often reads what that one asks for. Example, on a journal entry: `assert = [{ expr = "total_debit == total_credit", message = "The entry does not balance" }]`. **`now()`** (D88, amendment of 2026-12-23) is the time of the call and may be compared, in an assertion only, with a `date` or `datetime` field of the record: a `datetime` field with the instant itself, a `date` field with that instant's day in the platform zone (`OBOP_ZONE`, UTC by default), so `assert = [{ expr = "day <= now()", message = "A booking is played on its day or later" }]` holds from midnight of `day` there. The server reads the clock once per call and once more when a person approves a plan, so an approved action is checked at the time of the approval; a client cannot send it, and a field named `now` stays a field. An unset field is before every day and instant, so `day <= now()` holds for an empty `day`: write `is_set(day) && day <= now()` when the action needs one. The install gate refuses `now()` in a computed field, a `when`, a model rule (they get it in D88 slice 2), inside an aggregate's `where`, against another kind of field, and other than as one side of a comparison.

**The message in the language of the request (D52).** An assertion may carry a short `key` (`[a-z_]{1,40}`, unique within its action), which is the slot a label table translates the message in and the name a client can match instead of the English text:

```toml
assert = [{ expr = "total_debit == total_credit", message = "The entry does not balance", key = "balanced" }]

[labels.sv.model.accounting_move.action.post.assert.balanced]
message = "Verifikationen balanserar inte"
```

- **The value** follows the rules of any label text (3.7: plain text, one line, no `{ } < >`) with the limit of a description, 400 characters, so that the longest message fits. Only an assertion that has both a `key` and a `message` can be translated; a key in a label table that names no such assertion refuses the install (`labels.sv.model.accounting_move.action.post.assert.balancd: accounting_move.post has no assertion with a message and the key "balancd"`). `obop modules check --complete FILE` lists each keyed assertion that has no message in a language of the file (`accounting_move.post.assert.balanced.message (sv): missing`), and `obop modules labels TARGET LANG` puts every such message, in English, in the template.
- **The language of the request** is, in this order, the `lang` query parameter (`?lang=sv`), the `obop_lang` cookie, then the `Accept-Language` header with its q-values. A region reads as its language (`sv-SE` is `sv`), only `de`, `en`, `es`, `fi`, `fr`, `pl` and `sv` count, and a source that names none of them falls through to the next. This is the rule of the forum and the status page, which share the code. Note the order: a cookie outranks the header, so an app on the instance's own origin, whose browser sends a cookie that can differ from the language the app shows, must send `?lang=`. The back office does (on every command and approval, and `Accept-Language` too); `createObopClient({ getLanguage })` of `@obop/client` sends `Accept-Language`, which is enough for an app with no cookies (the mobile apps), and `languageParam: true` adds `?lang=` to `call` and `bulkCreate` for a web app.
- **The answer** is the message the package gave for that language, else the manifest's. English is the manifest's own language, so a request for `en`, a request that names no language, and a language the package has no message for are all answered with the manifest message, byte for byte as before. A translated refusal keeps the pattern of the original, `<translated message> (assertion <expression> failed)`, so a client that reads the suffix still can; an assertion refused inside an action that a `set_state` effect started is wrapped in the effect's text (`...nothing was changed: <model>.<action> on the related record: <message> (assertion ... failed)`), the message in it translated too.
- **REST only.** MCP and the command line keep the manifest message whatever they send, and so does every other refusal (a required field, a state error): only the message of a keyed assertion is translated.
- **The body of the 400** is `{"error": "<text>", "code": "assertion_failed", "hint": "...", "assert_key": "balanced"}`. `code` is on every refusal by an assertion, `assert_key` only when the assertion has a key (also when it was refused inside an action a `set_state` effect started: the key is unique within its action only, and the text names the action). A client that translates by itself reads `code` and `assert_key`, not the English text. Earlier, such a body was `{"error": "<text>"}`; the `error` text is unchanged.

**Model rules (Proposed, D88; the first slice is built).** A model may declare up to 8 `[[model.rule]]` tables, each with a `key`, an `expr` (true/false), an English `message` and `applies`:

```toml
[[model.rule]]
key = "ends_after_start"
expr = "end_minute > start_minute"
message = "The appointment ends before it starts: set an end time after the start"
```

The expression reads the record's own stored fields (not computed or numbered fields, images, files, the state that actions move, or personal, secret, sensitive or unclassified data) and no child records. Every `create` and `bulk_create` row runs every rule; an `update` runs a rule with `applies = "touched"` (the default) only when it changes a field the rule reads, so a record stored before the rule existed can still be changed in its other fields, and `always` runs on every update that changes something. The record writes of an action's effects are held to the rules of their model too. A false rule refuses the whole call with HTTP 400 `assertion_failed`, `assert_key` the rule's key, `message` the author's message (translated per 3.7 on REST), and the text `<message> (rule <key> failed)`; nothing is written. A rule that cannot be evaluated refuses with `M: rule K could not be evaluated, so nothing was changed`. Delete is not covered and stored records are not re-checked when a rule is installed. An unset field compares equal to the empty value, so write `is_set` guards where that matters. Not built (D88): one field of the record a `ref` points at (`poll_id.closes_at`), `id`, `now()`, `applies = "frozen"`, the body key `assert_scope` (a refusal by a rule and one by an action's assertion differ only by the text `(rule ...)` against `(assertion ...)`), and the rules in `/api/meta` and in the MCP tool descriptions.

**No overlap (Proposed, D88 amendment of 2026-11-17; built).** `[model.no_overlap]` refuses a record whose interval overlaps another record of the same key:

```toml
[model.no_overlap]
rule = "no_double_booking"
key = ["resource_id", "day"]
start = "start_minute"
end = "end_minute"
ignore_states = ["cancelled", "no_show"]
capacity = "resource_id.capacity"
message = "The resource is already booked at that time: pick another time or another resource"
```

The interval is `[start, end)`, so one booking may end when the next begins; `inclusive_end = true` makes the end part of it (`[start, end]`: a fiscal year's last day, so the next year starts the day after). `key = []` compares every record of the model with every other (fiscal years and periods, which have no shared field to group by; meant for models that hold few records). It runs on a create, on an update that changes the key, the start or the end, and on a move out of an ignored state (a cancelled booking taken up again); a move between two other states (confirmed to done) is not checked. It refuses like a rule (`assertion_failed`, `assert_key` the `rule` key). The refusal names no other record. The optional `capacity` names a reference field of `key` and a stored number field of the record it points to: at most that many records of one key may overlap at any moment (a training room that seats twelve), and an unset, empty or smaller-than-one value means one; a change of the capacity itself re-checks nothing. Appointments (`no_double_booking`, with the capacity of the resource), Planning (`no_double_shift`: one employee, one day) and Accounting 0.5.1 (`no_overlapping_years` and `no_overlapping_periods`, with `inclusive_end` and no key; U9) use it. Records stored before the rule are not re-checked until one of them is moved or taken up again, so two appointments that overlapped before the upgrade can still be confirmed and marked as held.

**Effects** run after the new state is set, in order, in one transaction with it: either the transition and every effect happen, or nothing does, sequence numbers included. They run with the caller's permissions and never more. Common keys: `kind`, `model` (what is written), `when` (an expression on the record after the transition; false skips the effect), `for_each` (repeat per child row of this record, with `$line.field` available; at most 500 in all), `as` (a `create` effect names its record for `$created.name`). Values (in `map`, `set`, `match`, `by`) are a constant (text, whole number, true/false) or `$self.field` (this record after the transition, computed fields included), `$self.id`, `$line.field`, `$line.id`, `$created.name`, `$now` (an instant: RFC 3339 UTC text, to the microsecond into a `datetime` field), `$today` (the date on the wall clock of the platform zone, `OBOP_ZONE`), `$caller` (who ran the action), `$null` (empties the field, as the undone match of a bank transaction empties the item it settled; refused for a required field); a text constant that starts with `$` is written `$$`. The kind of every value must fit its target field (a decimal into a decimal that keeps every digit, `$now` into a `datetime`, numbers into number or money, a ref into a ref to that model, a select into a select with at least its options...) and a `create` must set every required field. A constant is also held to the limits of its target field (D90) when the package is installed: a text constant longer than the field's `max_length` (or shorter than its `min_length`, or not in its `pattern`), or a number, decimal or date constant outside its `min` or `max`, is refused by `obop modules check` and the install gate (K44 c). A package that an older core installed with such a constant still loads when the server starts; that action is refused when it runs. A copied value is checked when the action runs: one that breaks a limit, such as a `longtext` copied into a shorter `text` field, refuses the action with `limit_violated` and changes nothing. The refusal keeps its code through the effect's context and says only what the field takes, because the value may come from a field the caller cannot read.

| `kind` | Keys | Does |
|---|---|---|
| `create` | `map = { field = value }` | Creates a record of `model`; governed fields start at their first option, a sequence is numbered, `own` defaults to the caller. |
| `update` | `set = { field = value }`, and `ref = "field"` or `children = true` (`via = "field"` if several) | Sets fields on the record a ref field of this record names, or on every `model` record that refers to this one. |
| `adjust` | `field`, `op = "add"/"subtract"`, `by`, and `ref = "field"` or `match = { field = value }`; `create_missing`, `min` | Adds to or subtracts from a number or money field. `match` finds the one record whose fields equal the values (several is an error; none is an error unless `create_missing`, which creates it from the match values and the amount; the value `$null` means the field is empty, and at least one other field needs a value); `min` is a floor the result may not go below. |
| `set` | `set`, optionally `when` | D95, see 3.10: sets fields of the record the action runs on, after the transition (no `model`, `ref` or `children`). |
| `set_state` | `action`, and `ref` or `children` | Runs an action of `model` on the related records. That action's group, from-state, required fields, assertions, sequences, effects and the caller's visibility of the record all apply; a chain is at most 4 deep and may not loop. |

```toml
  [[model.action]]
  name = "confirm"
  description = "Confirm the order and prepare its invoice"
  field = "state"
  from = "draft"
  to = "confirmed"

    [[model.action.effect]]
    kind = "create"
    model = "invoice"
    as = "invoice"
    map = { sale_order_id = "$self.id", party_id = "$self.party_id" }

    [[model.action.effect]]
    kind = "create"
    model = "invoice_line"
    for_each = "lines"
    map = { invoice_id = "$created.invoice", quantity = "$line.quantity", unit_price_minor = "$line.unit_price_minor" }
```

Rules the engine keeps: the caller needs the write group of every model an effect writes and the group of every action it starts, or the whole action is refused before it runs (`order.confirm also changes invoice records, which needs the invoicing.user group`); a record the caller cannot see (3.9) is not available to an effect; an agent that triggers an action reaching an `approval = true` action only proposes the whole operation, and the approver must hold all the groups; the 500-record cap, the effect count and the nesting depth are enforced with clear errors; a failure names the effect (`order.confirm: effect 3 (adjust) failed, nothing was changed: ...`). Seeds and direct store writes run no effects. Each bundled workflow is listed in section 12.

**What an effect cannot write.** An effect writes a record the way the generated `create` and `update` do, and runs **no guard or wrapper** that a module put on a command. So some records are closed to the effects of a package:

- records with no generated `create` and `update`, changed only by commands of their own (the branding, the single sign-on provider, the settings, the logs);
- the signing records (`sign_request`, `sign_link`, `sign_copy_link`), which only `sign`'s own actions write;
- records whose module refuses effects, because its guards decide who may write them, what is sealed or what needs a person: `connection`, `provider_policy`, `consent` ([CONNECTORS.md](CONNECTORS.md)), `mail_server`, `outbound_mail`, `mail_template` ([spec/mail.md](spec/mail.md)), `mileage_trip` and `mileage_point`.

The install gate refuses a package with an effect on one of them that it does not declare itself (`... writes connection, which is changed by its own commands only, so no action effect can write it`), and the engine refuses the same write when an effect runs, also for an administrator. A package installed before this rule still loads; an action of it with such an effect now fails and changes nothing. A module written in Rust that guards a model of its own the same way calls `Dispatcher::refuse_effects`. On every other record the guards and wrappers are still not run for an effect: an effect that writes an invoice, an order, a journal entry or a leave request is held by the rules of the model itself (kinds, required fields, references, governed state, frozen records), and not by the extra checks that a module puts on the command.

### 3.9 `[model.access]`: row-level access (D58)

Group checks decide which commands a person may call; access rules decide which *records* they see. Optional, one per model, written after the model keys.

| Key | Type | Meaning |
|---|---|---|
| `own` | string | A text (or ref) field holding the user id (login name) of the person the record belongs to. That person sees and edits it. On create it defaults to the creator. |
| `via` | string | A ref field: the record is visible when the record it points at is (and that model's own rules apply, up to 4 hops, no cycle). Tasks follow their project, tiles their dashboard. The answer for a parent depends on how many hops were used to reach it, and never on which other records were asked about first. |
| `public_field` | string | A bool field (stored or computed): everyone who may read the model sees the record when it is true. |
| `shared_with` | string | A text field of user ids separated by commas, semicolons, spaces, tabs or line breaks (the ASCII separators `, ; space tab LF CR FF VT`; nothing is trimmed, so a non-breaking space is part of an id): those people see the record. |
| `see_all_group` | string or array | The holders of this group (or any of these groups) see every record. |

A record is visible when **any** rule grants it; `platform.admin` sees everything; without `[model.access]` all records of a readable model are visible. Enforcement is in the command layer for every surface (REST, MCP, CLI): `get`, `list` and `search` (the filter is applied before the user's filter, order, page and count, so `total` counts only visible rows), `update`, `delete`, actions (and the actions effects start), the referrers a refused delete names, and ref validation: a record the caller cannot see answers **exactly like one that does not exist** (`no hr_leave_request <id>`; a ref to it fails as a ref to nothing). An agent has its owner's identity and the intersection of its owner's groups and its scopes. On create a person who cannot see the result is refused (`would not be visible to you (set employee to yourself)`), and an update cannot move a record out of the caller's own sight; both refusals carry the code `creator_blocked` (400, U19), so a client need not read the English text. `/api/meta` reports the rules under `access`, and the backoffice says so on an empty list.

```toml
[[model]]
name = "hr_leave_request"
read_group = "hr.user"
write_group = "hr.user"

  [model.access]
  own = "requested_by"
  see_all_group = "hr.manager"
```

Limits, stated plainly: the rules are about whole records, not fields (use `group` for columns); a computed total in a read counts only the children the caller may see while `OBOP_CHILD_TOTALS_IN_DATABASE` is on (D105 Decision 8; it is off by default, and then a total counts every child; an assertion, a guard, an effect and a delete rule always read every child), so give the children a rule of their own or `via` the parent; the `aggregate` option of `search` counts only the records the caller may see; uniqueness is global, so a refused duplicate reveals that some record holds the value; a record whose owner field is empty or is not a login is visible to the managers only; existing records get no owner when a model gains `own`.

### 3.10 UI hints (D95)

PROPOSED (D95). Every key is optional; a package that uses one writes `requires_core = "^0.2.2"`. The display hints are only checked and served (`/api/meta`, `obop__meta`); the rules marked **server** are enforced on every surface (REST, MCP, the CLI, `bulk_create` and imports, and records an effect creates). Field names in every key are checked against the model; a ref path `a.b` against the model the ref points at.

```toml
[module]
home = "projects_task"          # where the app opens: a model of the module, or "overview"
launcher = false                # not on the launcher (it lives under another app)

[model.ui]
title = "{code} {name} | {name}"     # placeholders {field} and {ref.field}; | separates alternatives
subtitle = "{project_id.name}"
list = ["name", "project_id", "due", "amount_minor", "state"]   # list columns, in order (at most 20)
card = ["name", "amount_minor"]      # kanban card fields (at most 12)
card_sum = "amount_minor"            # the number, money or decimal field a column adds up
quick_create = ["name", "project_id"]
order = "due desc, name asc"         # at most 4 fields, asc or desc
default_view = "kanban"              # list, kanban, calendar, pivot, graph, gallery, grid, timeline, tree
menu = "main"                        # main, configuration, reporting, hidden
menu_section = "Work"
menu_order = 2                       # -1000 to 1000
calendar = { start = "due", end = "due", color = "project_id" }   # date or datetime; select or ref
report = { rows = "project_id", cols = "state", measure = "amount_minor" }
public_url = "/blog/{slug}"          # where a record is seen on the public site

[[model.ui.section]]                 # a titled group of fields in the form (at most 20)
label = "Billing"
fields = ["amount_minor", "currency"]
collapsed = true
show_in = ["done"]                   # only while the state is one of these options

[[model.ui.filter]]                  # a saved filter of the control panel (at most 20)
label = "Due this week"
where = "due <= today+7 && state != done"

[[model.child]]                      # a model drawn inside this form, besides <model>_<x>
model = "projects_task_note"
via = "task_id"                      # its ref to this model
shape = "list"                       # lines, list, images or translations

[[model.field]]
name = "due"
description = "When it is due"
class = "none"
kind = "date"
default = "today+7"                  # server: filled on create when the field is left out
[model.field.ui]
warn_before_days = 3                 # amber this many days before, red once past (date, datetime)

[[model.field]]
name = "unit_price_minor"
description = "Price per unit"
class = "financial"
kind = "money"
fill_from = "product_id.list_price_minor"   # server: copied on create when the ref is set
[model.field.ui]
aggregate = "none"                   # sum, avg or none (number, money, decimal)
currency_from = "order_id.currency"  # a text field, of this record or through a ref

[[model.field]]
name = "product_id"
description = "The product"
class = "none"
kind = "ref"
to = "product"
ref_filter = "active = true"         # server: a picked record must satisfy it

[[model.field]]
name = "recorded_by"
description = "Who recorded it"
class = "public_directory"
personal_data = true
default = "$user"
readonly = true                      # server: only the server writes it

[[model.action]]
name = "reject"
description = "Reject the request"
field = "state"
from = "submitted"
to = "rejected"
[model.action.ui]
danger = true                        # to the overflow menu, behind a confirm
confirm = "Reject this request?"
done = "Rejected"
group = "close"                      # actions with the same group show as one entry
needs = ["reject_reason"]            # server: may come in the action's input, written first
not_by = "submitted_by"              # server: the person in this text field may not run it
```

| Key | Where | Values and rules |
|---|---|---|
| `home`, `launcher` | `[module]` | `home`: a model of the module or `"overview"`. The bundled finance and supply apps keep one landing rule: an app whose menu shows Overview opens on it (Accounting, Inventory, Purchase, Manufacturing); the others have no Overview in their menu and open on their main list. `launcher = false` keeps the app off the launcher. |
| `title`, `subtitle` | `[model.ui]` | A template of at most 200 characters: `{field}`, `{ref.field}`; ` \| ` separates alternatives and the first whose placeholders are all set wins. No markup. |
| `list`, `card`, `quick_create` | `[model.ui]` | Field names of the model, no repeats (at most 20, 12 and 12). |
| `card_sum` | `[model.ui]` | A number, money or decimal field. |
| `order` | `[model.ui]` | `field [asc\|desc]`, comma separated, at most 4. |
| `default_view`, `menu` | `[model.ui]` | One of the values in the example. |
| `menu_section`, `menu_order` | `[model.ui]` | A label of at most 40 characters; a whole number from -1000 to 1000. |
| `calendar` | `[model.ui]` | `start` (required) and `end`: date or datetime fields; `color`: a select or ref field. |
| `report` | `[model.ui]` | `rows`, `cols`: fields; `measure`: a number, money or decimal field. |
| `[[model.ui.section]]` | | `label` (at most 80 characters), `fields` (at least one, at most 40), `collapsed`, `show_in` (options of a field the model's actions move). |
| `[[model.ui.filter]]` | | `label` and `where`, a filter (below) on the model's own fields; `$field` is not allowed here. |
| `default_filter` | `[model.ui]` | The `label` of one of the model's `[[model.ui.filter]]`. A list opened without a search of its own (and without a favorite marked default) starts with that filter on; the person removes it like any filter. The browser applies it; a `list` or `search` call is not narrowed by it. `hr_leave_request` uses it to hide refused leave (`Not refused`). Needs a core that has the key (an older one refuses the unknown key). |
| `public_url` | `[model.ui]` | A path starting with `/`, placeholders of the model's own fields and `{id}`, the record's id. The back office offers the link for a published record only (`state = published`, or a true/false field `published` that is on) and only while the public site is served. |
| `[[model.child]]` | | `model` (a model with the ref `via` to this one), `shape`. The meta `children` lists these and the models `<model>_<x>` with exactly one ref to the model (the rule of `for_each`), each only when the caller may list it. |
| `default` | field | **Server.** A literal of the field's kind (text, a whole number, true/false, a date `"2026-01-01"`, a select option, a decimal as text), `"today"` or `"today+N"` (N from 1 to 3660; date fields), `"$user"` (the person; text fields), `"$instance.currency"` (`OBOP_CURRENCY`, else the currency chosen under Customize, else EUR, D122; text fields), `"$open:<model>"` (a ref to `<model>`, which must have a state field with the option `open`: the one record in `open` the caller sees, none when there are none or several). `"$$"` starts a literal dollar sign. Not on a computed, numbered, state or file field. Applied on create only, to a field the input leaves out; a value sent, `null` included, is kept. |
| `fill_from` | field | **Server.** `ref.field`: on create, when the ref is set and the field is left out, the value of the field of the record the ref points at (computed fields included), when the caller reads it in clear (holds the field's group and sees the record, and, for an agent, the class is not masked). Otherwise the field stays empty. It also stays empty when the value is no email address and the field has `pattern = "email"` and is neither required nor `readonly`: a field left out is filled again, so the record could not be saved without the address. Applied after the defaults, so it can follow a defaulted ref. The kinds must fit (text from text or select, number and money from each other, a picture from a picture field whose size limit is not larger, the same kind otherwise; a file is not copied). A copied picture is held by both records, and the save rule for pictures stays: a person may save only a picture they can already read. Into the model's `access.own` field it is applied again when an update moves the record to another source, and when the source field itself changes to a new value every record filled from it follows (R12: an employee's `user` set or corrected gives the leave filed for the employee to that login; a value that becomes empty moves nothing; the caller needs the write group of the records that move). With `readonly` (hr's `requested_by`, R1) nobody names the owner by hand. |
| `readonly` | field | **Server.** `true`: a create that sends a value, or an update that changes it, is refused with 400 `readonly_field`. Sending the stored value back is fine. Defaults, `fill_from` and effects still write it. A required readonly field needs a `default` or a `fill_from`. |
| `ref_filter` | ref field | **Server.** A filter (below) on the target model. Checked on create, and on update when the ref or a `$field` it reads changes (a record that stopped fitting does not lock the ones that name it); refused with 400 `ref_not_allowed`. Served for the picker. |
| `display` | `[model.field.ui]` | `time_of_day`, `duration_minutes`, `percent`, `percent_bp`, `km_from_m`, `epoch_seconds` (number, money, decimal); `markdown`, `tel`, `email`, `url`, `address` (text, longtext). |
| `aggregate`, `tones`, `warn_before_days`, `hidden`, `currency_from` | `[model.field.ui]` | `sum`, `avg`, `none`; option to `ok`, `bad`, `warn`, `info`, `neutral`; 1 to 365 days on a date or datetime; `true` keeps the field out of lists, cards and the form (still in the API); a text field path, on a money or decimal field. |
| `readonly_when` | `[model.field.ui]` | A true/false condition on the same record, in the part of the expression language the browser evaluates (as the `when` of `shows_option_of`, 3.8; at most 400 characters), on a field a person edits (not computed, numbered or `readonly`). While it holds on the **saved** record, the form shows the field read-only; a new record is never held by it, so a field the server takes only on create can say `"true"`. It may also read `$user`, the login of the person viewing the record, as text (`driver != $user`); no other expression may (an action's assertion, a computed field or the `when` of `shows_option_of` refuses it). A hint only: the server answers exactly as before, so it should say what a guard of the module or a D77 guard already holds. The built-in `mileage` uses it on the trip, so a reviewer or an administrator no longer sees inputs that a save would refuse (`driver != $user || state == "in_review" || ...` on the driver's fields; an administrator who is no reviewer still sees `reject_reason` as an input on a trip in review, because the browser does not know the viewer's groups) (the phone app's create is untouched). Needs a core that has the key (an older one refuses the unknown key). |
| `primary`, `danger`, `confirm`, `done`, `group` | `[model.action.ui]` | Not both `primary` and `danger`; texts of at most 200 characters; a lowercase name. The back office asks the `confirm` question wherever the move can start (the button, "Move to…", the status bar, a kanban drop or next step, a list cell, the command palette); an action without `confirm` whose target state no action of the model leaves, whatever group may run it (`one_way` of the action in `/api/meta`, #102), gets a question of its own that says so; a step that a manager decides afterwards (a leave request) is not one. An action without `from` counts as a way out of every state, unless the module that guards it in code says where it may start (`Dispatcher::starts_only_in`, U76: Mileage's discards start only before confirm, so confirming a trip is one way). |
| `needs` | `[model.action.ui]` | **Server.** At most 8 stored fields of the model (not computed, numbered, state or file). The action's input may carry them; they are checked like an update and written in the same unit before the assertions, so the assertions see them. While one is still empty the action is refused (`<model>.<action> needs <field>: give it in the input of the action`). |
| `not_by` | `[model.action.ui]` | **Server.** A text field holding a user id: the person named there may not run the action (403 `denied`), administrators included, also when another action starts it. |

**Filters** (`ref_filter`, `where`): clauses `field op value` joined by `&&` (at most 8), `op` one of `=`, `!=`, `<`, `<=`, `>`, `>=`; a value is `true`, `false` or `null` (with `=` and `!=` only), a whole number, `"quoted text"`, a bare word (an option, a code), `today` or `today+N`, `$user`, or, in a `ref_filter` only, `$field` (a field of the record being written). A missing value equals `null` and, for a true/false field, `false`. Numbers and decimals compare as numbers, dates and texts as text.

**The effect `set`** (3.8): `kind = "set"` with `set = { field = value }` and usually a `when` changes fields of the record the action runs on, after the transition (`set = { published_on = "$today" }`, `when = "!is_set(published_on)"`). It takes no `model` (or the model's own name), `ref`, `children` or `for_each`; the values are those of 3.8.

**Plurals and English names** (3.7): `[labels.<lang>.model.<m>] plural = "..."`, and `packages/labels/en/<id>.toml` for the bundled packages: `[labels.en.model.<m>] name = "Journal entry"`, `plural = "Journal entries"`. `/api/meta` serves `plural` (English) and `plural_labels` (every language).

**Errors.** `readonly_field` and `ref_not_allowed` (400) carry `error`, `code` and `hint`; a refusal by an assertion carries `message`, the author's sentence without the expression, on REST and MCP.

**In Rust** (built-in modules): `FieldDef::default_value("today+7")`, `default_int(n)`, `default_bool(b)`, `fill_from("ref.field")`, `readonly()`, `ref_filter("...")`, `display("...")`, `aggregate("...")`, `tones(&[("lost", "bad")])`, `warn_before_days(n)`, `hidden()`, `currency_from("...")`; `CommandDef::primary()`, `danger()`, `confirm("...")`, `done("...")`, `in_group("...")`, `needs(&["..."])`, `not_by("...")`, `ui(ActionUi {..})`; `ModelDef::with_ui(ModelUi {..})` (children in `ModelUi::children`); `ModuleMeta::home("...")`, `off_launcher()`; `Effect::set_self(model, &[("field", "$today")]).when("...")`; `Dispatcher::refuse_always(module, "model.command", reason)` for a command that is refused for everyone, so `can_*` in meta says so.

### 3.11 `[model.guard]`: records that are frozen (D77)

PROPOSED (D77, the command-layer part). A guard says when a record can no longer be changed: a posted invoice, a confirmed order, an entry in a closed month, the lines of any of them, a log. The command layer checks it on every write of every surface (the generated update and delete, `bulk_create`, the fields an action `needs`, every effect) and refuses with **409 `immutable_record`** and a sentence. A package that uses it writes `requires_core = "^0.2.2"`. `/api/meta` serves `guard`, so the interface can show the lock.

```toml
[model.guard]
immutable_when = ["posted", "cancelled"]     # states of the model's governed select (or { field, values })
mutable_fields = ["note"]                    # still editable on a frozen record
exit_to = ["reversed"]                       # the one action that moves a frozen record there
# exit_to = [{ to = "cancelled", action = "cancel", may_change = ["cancel_reason"] }]
no_delete_when = ["cancelled"]               # never deleted in these states (frozen ones never are)
lock_date = { field = "date", closed_by = "accounting_period" }   # or setting = "accounting.lock_date"
message = "A posted entry cannot be changed. Reverse it to correct it."

[[model]]
name = "accounting_move_line"
# ...
[model.guard]
children_of = "move_id"                      # frozen while the move is
```

A record is **frozen** when its state is in `immutable_when`, when its `lock_date` field falls on or before the date in the setting (or inside a period of the `closed_by` model whose select says `closed`), or when the parent named in `children_of` is frozen (up to four parents). Frozenness is decided by the record as it was stored when the call began, so an action that posts a record may still write what posting writes. On a frozen record:

- `update` may change only `mutable_fields`; sending the record back unchanged is fine (for an agent, a field it is shown masked is unchanged only when it sends back the token it was shown for that field, or leaves an empty field empty: any other value counts as a change whatever it is, so that the answer never tells whether a guess equals the stored value; the same holds for the rule that an action a module wraps is not mixed with an edit);
- its state moves only along an `exit_to` edge, by that edge's action, which may also change its `may_change` fields (the fields it `needs` included);
- `delete` is refused; so is deleting a record in a `no_delete_when` state;
- its children cannot be added, changed, moved or deleted, and no record can be moved onto it;
- a new or changed `lock_date` field may not fall in the locked range.

`append_only = true` stands alone: records are created and read, never changed or deleted.

A guard of `mutable_fields` alone (no `immutable_when`, `lock_date`, `children_of` or `append_only`) freezes every saved record: once created, only those fields change, and the record is not deleted. A stock item keeps its product, location and lot, while its quantity and reorder level move (`inventory`). Its refusal says the record keeps what it was created with and names the fields that still change, and its `hint` says so too: no action reopens such a record, so it does not get the hint of a frozen state ("Use the action that reopens it").

| Key | Rules (the gate refuses with `<module>.<model>.guard.<key>`) |
|---|---|
| `immutable_when`, `no_delete_when` | A select that an action of the model moves; values among its options; for `immutable_when`, not the first option (a record is born unfrozen). The list form needs exactly one governed select. |
| `mutable_fields` | Stored fields (not computed, numbered, governed, the lock field or the `children_of` field). |
| `exit_to` | Needs `immutable_when`. The action is a declared action that moves the same field to `to` and starts in an immutable state or in any state. Every action that can start in an immutable state must be listed, so no action is refused at run time for a reason the package could state. `may_change`: stored fields. |
| `lock_date` | `field`: a date field (not a datetime). Exactly one of `setting` (one to four dotted lowercase words; the value in the instance settings is a date `YYYY-MM-DD`) and `closed_by` (a model with date fields `start_on`, `end_on` and a select with the option `closed`). |
| `children_of` | A ref field of this model whose target model has a guard; at most four parents, no cycle. |
| `message` | Plain text of at most 200 characters; what the interface says about a frozen record. Display only. |

**In Rust** (built-in modules): `ModelDef::with_guard(Guard::frozen_in("state", &["posted"]).exit("cancelled", "cancel", &[]).mutable(&["note"]).lock_by_closed("date", "accounting_period").message("..."))`, `Guard::child_of("order_id")`, `Guard::append_only()`, `.no_delete_in(..)`, `.lock_by_setting(..)`.

Not built yet (D77): the database trigger that holds the same rule for writes outside the command layer, the guard rows and the role split. A handler that writes the store directly is not held to the guard.

### 3.12 Indexes: `index = true` and `[[model.index]]` (D78)

RATIFIED (D78, OR-45; the declared and automatic indexes; built in this release as described here). Every key is optional. A package that uses one writes `requires_core = "^0.2.3"` (the patch number the integration commit gives this wave, see "Compatibility policy" and the open item there; an older core refuses the keys because of `deny_unknown_fields`).

```toml
[[model.field]]
name = "customer_id"
kind = "ref"
to = "party"
index = true            # one ascending btree on this field (the id is appended)
# ...

[[model.index]]
fields = ["state", "-due_date"]     # one to four stored fields; a leading - is descending
where = [{ field = "state", op = "ne", value = "cancelled" }]   # optional, at most three conditions

[[model.index]]
fields = ["title"]
kind = "trigram"                    # for `contains`: exactly one text or long text field, alone

[[model.index]]
fields = ["code", "company_id"]
unique = true                       # sugar for D57: `code` unique_with `company_id`
```

| Key | Rules (the gate refuses with `<module>.<model>` and the problem) |
|---|---|
| `index = true` on a field | A stored field of any kind except `longtext` (a btree on long text is refused), `image`, `file` and computed. One ascending btree `(model, expression, id)`. |
| `fields` | 1 to 4 stored fields of the model, no repeat; a leading `-` is descending; the id, bytewise ascending, is always appended. |
| `kind` | `btree` (the default) or `trigram` (exactly one `text` or `longtext` field, no direction, no `where`; needs the extension `pg_trgm` and an ICU build, otherwise the index is reported as unsupported and nothing fails). A members index is made only for `access.shared_with`. |
| `unique` | `btree` only, no `where`, no direction. Desugared when the manifest is read into D57's `unique` of the first field with the others as `unique_with`, so one uniqueness path remains. A field that is unique already refuses it. |
| `where` | At most 3 conditions, all of them must hold. `{ field, op = "eq" or "ne", value }`, `{ field, op = "in", values = [...] }` (1 to 10), `{ field, op = "is_null" }` (`value = false` for "is not null"). The field is stored, not a decimal, not long text. A value has the field's kind (a select value is one of its options; a number or money a whole number; a bool) and a text must match `^[A-Za-z0-9 _.@:+-]{0,64}$`: that grammar is the injection defence, DDL is built only from validated names and these literals. |

Caps: 12 declared indexes per model, 60 per package, and 24 per model counting the automatic ones. A declared index that equals an automatic one is not counted and not built twice. The messages begin with the package and the model (`package fleet declares 13 indexes on model fleet_trip; at most 12`).

**Automatic indexes** (the platform makes them without being asked, and counts them in the 24 and not in the 12 or the 60): a btree `(model, expression, id)` for every stored `ref` field (`access.via` included), for `access.own` and for every field an action moves (a governed state field); a members GIN index for `access.shared_with`; a btree for a stored boolean `access.public_field` (a computed one has none); `created_at` of a tracked model; and one system index `(model, id)` on the whole table. `updated_at` is indexed only when a package declares it, because every write changes it.

**A value of an indexed text field** is at most 1,000 bytes. `create` and `update` (and every writer that checks values) refuse a longer one (`<model>.<field> is indexed and holds at most 1000 bytes`), because a btree row above 2,704 bytes makes the database refuse the INSERT; the same limit protects the D57 unique indexes. The text values that one index row holds together (the columns of one index, or a D57 unique field with its `unique_with` fields) are at most 2,000 bytes in all (`<model>.<fields> are indexed together and hold at most 2000 bytes in all`), because the 2,704 bytes are the limit of the whole row. A stored value is not checked again until it is changed. A field that only a members or trigram index reads has no such limit.

**Names and builds.** An index is named `obop_ix_<model, first 20 characters>_<16 hex of the SHA-256 of its definition>`, so any change of expression, direction, condition or of the expression version is a new name and the old index shows as an `orphan` (reported, dropped only by `obop storage index prune --yes`). A package install returns at once; queries stay correct, without the index, until it is valid. Indexes are built on PostgreSQL only (memory and SQLite keep none). The statements are `CREATE INDEX CONCURRENTLY`, one at a time, on a connection of their own: see docs/DEPLOY.md "Declared and automatic indexes".

**Not built in this release:** the model `storage_index` (and so a REST, MCP or interface surface for the index list and build; the CLI is the surface), the Customize Storage tab, the automatic `Pg::find` slot form (D78 Decision 10), keyset paging, and the 300,000-row and kill tests of D78's acceptance list.

### 3.13 `layout = "typed"`: a model with a table of its own (D104, first package)

**Status.** RATIFIED (D104, OR-43; amended by OR-47 and OR-48). The first package of D104 (Q6a) builds the declaration, the table on PostgreSQL, the write contract on every backend and the manifest kinds `numeric`, `json` and `text_list` (section 4). It does not build the conversion of a model that already holds records (`obop storage layout ...`), the DDL of a package update that changes the columns, the D78 indexes or the roles of a typed table (see "Not built" below).

A model may say `layout = "typed"` (the default is `"document"`). On PostgreSQL the model then has a table named as the model, in the schema of the connection, with one real column per stored field, the key column `id` first and `obop_seq bigint` last (the one counter that orders every record of the database). Memory and SQLite keep the records as documents under the same write contract.

| Key | On | Meaning |
|---|---|---|
| `layout` | `[[model]]` | `"document"` (default) or `"typed"`. |
| `id_type` | `[[model]]` | The key column: `text` (default), `uuid`, `bigint`, `integer` or `smallint`. With an integer key, a filter or order on `id` compares it as a number (`id` 9 before 10), and a filter value that is not a whole number is refused; with `text` or `uuid` ids order as bytes. Ties of every order end at the id, as a number for an integer key and in byte order for the others, in the database and in memory alike, so a keyset page of an integer-key model is answered by the database (OR-48, Q176). |
| `id_default` | `[[model]]` | `none` (default), `uuid` (`gen_random_uuid()`), `sequence` (a sequence the column owns, as `bigserial`), `identity` (`GENERATED ALWAYS AS IDENTITY`) or `identity_by_default`. |
| `pg_type` | `[[model.field]]` | The exact column type: `text`, `uuid`, `smallint`, `integer`, `bigint`, `numeric` (each value keeps its own scale), `numeric(p,s)`, `date`, `timestamptz`, `boolean`, `jsonb` (the kind `json`), `text[]` (the kind `text_list`) or `enum:<name>`. Without it the default of the field's kind: `bigint` for `number` and `money`, `numeric(p,s)` for `decimal`, `numeric` for `numeric`, `jsonb` for `json`, `text[]` for `text_list`, `date`, `timestamptz` for `datetime`, `boolean`, `text` for the rest. The install gate refuses a kind on a column that does not fit it; a `text` field can no longer be an unconstrained `numeric` column. |
| `not_null` | `[[model.field]]` | `NOT NULL`. Needs `required`, a `pg_default`, an `identity` or `generated`. |
| `pg_default` | `[[model.field]]` | `now()`, `CURRENT_DATE`, `gen_random_uuid()`, `(now() AT TIME ZONE '<zone>')::date`, or a literal of the type. PostgreSQL computes the first four. |
| `identity` | `[[model.field]]` | `always` or `by_default`, on an integer field. |
| `generated` | `[[model.field]]` | A stored generated column: fields of the model, literals, casts, `+ - * /`, `\|\|`, `extract(<field> FROM x)`, `md5`, `lower`, `upper`, `coalesce`, `nullif`, `abs`, `round`. The DDL is printed from the parsed tree, never from the text. The field is then read-only. |
| `collation` | `[[model.field]]` | `COLLATE "<name>"` of a text column. It must exist and be deterministic (checked when the table is made). Under the database's text rules (`OBOP_QUERY_COLLATION` other than `obop`) a filter, order or `contains` on the field and the group order of an aggregate follow this collation instead of the instance's; under `obop` and on memory and SQLite they follow obop's own rules. |
| `[[pg_enum]]` | manifest | `name` and `labels` in sort order; a `select` field with `pg_type = "enum:<name>"` has that type, and its options must be the labels in the same order. |

**The contract, on every backend.** A write of a typed model is refused, whole, when it sets a key that is not a stored field, a value its column cannot hold (a number in a text field, `5.0` in an integer, `"2026-02-30"` in a date, an instant that is not `YYYY-MM-DDTHH:MM:SS.ffffffZ`, a decimal with too many integer digits, a label that is not one, a uuid that PostgreSQL would refuse), a change of a generated field, or a `not_null` field with no value. The message names the model, the record and the field, never the value. A JSON null and an absent key are one value, and a typed record never answers `"f": null`, except in a `jsonb` column, where a JSON null is a value of its own, stored as `'null'`, and stays apart from an absent key (OR-47). A `required` `json` field accepts a JSON null as a present value and still refuses an absent key, in both layouts (the owner's ruling of 2026-12-04, OR-47). A `text[]` holds NULL elements, each in its place (OR-47). A `date` and an instant are held as PostgreSQL holds them: a date from 4714-11-24 BC to 5874897-12-31 AD, an instant to 294276-12-31T23:59:59.999999Z, and `infinity` and `-infinity` in both, written as PostgreSQL writes them (`0044-03-15 BC`, `5874897-12-31`; OR-47 (e), pull request 238). The command layer takes the same range: a typed model's date field takes `YYYY-MM-DD` with a year of four to seven digits, ` BC` after a year before 1 AD (`0044-03-15 BC`, there is no year 0), and `infinity` or `-infinity` in any case (`+infinity` too, as PostgreSQL reads them; an instant is also `Infinity`), and its datetime field takes the same RFC 3339 as every other model, with a year of four to six digits, ` BC` after the instant for a year before 1 AD (`0044-03-15T10:00:00Z BC`), and the two infinities; a value outside 4714-11-24 BC to 5874897-12-31 (294276-12-31T23:59:59.999999 for an instant, after the offset is applied) is refused in the words of the plain kinds, and so is `epoch`, `now` and a date with a single digit. A date is stored and answered in the canonical form (`infinity`, not `Infinity`; an instant in UTC with six fractional digits, a year of four digits at least). Filters (`eq`, `ne`, `in`, `gt`, `gte`, `lt`, `lte`, `is_null`, also with a `bucket`), orders, the cursors of `after`, `min` and `max`, buckets in a zone, computed fields, rules (`[[model.rule]]`, `no_overlap`), the `ref_filter` of a reference to a typed model and the limits `min` and `max` of a date field compare values by their place on the calendar, with `-infinity` below and `infinity` above every value, never as text (the text of year 10000 sorts below that of year 9999); a bucket of `infinity` is `infinity`. An instant cut in a zone has the zone's rules past the years its database holds, as PostgreSQL has them; an instant within a day of either end of the range, in a zone that moves the clock out of it, has no bucket and the call is refused (PostgreSQL's own `timestamp out of range`). Before 1970 the offset of a zone is the one in the tzdata that obop bundles, which folds a zone that was once a link into the zone it points to; a PostgreSQL built with the `backzone` option (the packages of some distributions) keeps the older offsets of such zones (a reviewer found Europe/Stockholm before 1900, +00:53:28 here and +01:12:12 there, among about 600 zones, and none from 1970 on). So a bucket of an instant before 1970 in a zone, when that instant lies within the difference of local midnight, can name another day in the evaluator than in a statement of such a database; instants in UTC and from 1970 on are not affected. Every other model keeps the years 0001 to 9999 and the forms it had. On SQLite the counter of a drawn key (a sequence or an identity key) is kept in the file, so a restart never gives a number out again (OR-48, Q175). A decimal with more fractional digits than its scale is rounded half away from zero, which is what `numeric(p,s)` does; a `numeric` value is kept as PostgreSQL prints it (`"1.50e1"` becomes `"15.0"`); a uuid is stored as PostgreSQL prints it.

**Where the three kinds are refused.** `json` and `text_list` have no sort key: a filter, an order, a group or an index on one is refused. The install gate also refuses a `numeric`, `json` or `text_list` field in an expression (a computed field, an assertion, a rule, a display condition), in `unique` or `unique_with` and in a model rule, because the expression language would compare a `numeric` as text and count a `json` value or a list as empty.

**A reader in SQL (D99 Decision 18, pull request 241).** A native module that owns SQL may read the table of one of its own typed models in its own statements. It declares `NativeModule::sql_reads` (a model and the columns, personal ones named apart), and obop grants the module's group role `SELECT` on exactly those columns and nothing else of the table, and makes the view `_own_<model>` (a `security_invoker` view with those columns) in the module's schema, which is the name a step and a statement use. Only a typed model can be read (a model on the document layout has no columns); only a model of the module itself; never a field of the class `secret`, a field with no class or a field hidden on every screen; a column of personal or sensitive data only when it is named apart. The row rules, field groups and masking of the command layer are not applied by SQL: the module sees every row of the declared columns. A model with row-level access rules (D58) needs no acknowledgement for a plain column, and that is deliberate: a field group is acknowledged because it belongs to a field, and a row rule belongs to the model, so declaring the read is the author's statement that the module's SQL sees every row. A column that PostgreSQL generates (D104 `generated`) counts as the strictest class of the fields its expression reads. A typed table holds the live records, so a deleted record is not there, and an archived one is a row like any other. A field with a permission group of its own is named apart like a personal one, and the registry has no sealed kind of field, so an opaque value in a field that is not hidden or secret is not found: class it `secret`. A step cannot write the table through the view: the lint refuses a statement that names the view anywhere but after `FROM`, `JOIN` or `USING` (the escapes of a string are decoded first, and a line feed, a carriage return or both are the end of a line, as for the server), and the database refuses what the lint cannot see, for an owner role that is not a superuser because it holds no write right on the view (`42501`), and for any owner role, a superuser too, because three rules on the view make a write to it, or to a view over it, fail. The lint reads words and not values, and the owner role owns the table, so a statement that names the table in a way the lint does not read (an alias, a common table expression or a table that has the name of the store's own schema, when that schema is not `public`) still writes it, and can make a view of the module's own schema over it that shows a column the module did not declare: the owner role is trusted code (D99 Decision 11). A column that the module reads can leave it through a copy in a table of its own that it exports (Decision 17); the importing module needs no declaration. `obop storage layout revert` is refused while a module reads the model. See docs/DEPLOY.md, "Reads of a module's own typed models", and D99 Decision 18.

**Not built (Q6a).** Each of these is named in D104 and is left to a later package: a `numeric`, `json` or `text_list` field in an expression or a rule of uniqueness (refused, see above); a value of a `date` or `datetime` field of an action effect that is written as a constant (a literal of `Src::Const` in an action keeps the years 0001 to 9999; a typed model's dates arrive through `create`, `update`, `bulk_create` and the reads of other fields); the numbers inside a `json` value (a JSON number is held as a 64-bit integer or float in this process, so `1.50` arrives as `1.5`, and the normalisation of a `jsonb` value is PostgreSQL's only); the in-memory key of a `numeric` value outside `obop_values::Decimal` (more than 38 significant digits, `NaN`, the infinities), which has no key on memory and SQLite while the database orders it; the case of non-ASCII text in a generated `lower` or `upper` on memory and SQLite (PostgreSQL computes it; the other backends refuse the write); the note of `obop modules check` that the table is PostgreSQL's only; a way to declare the layout from Rust through the native API (built with D99 Decision 18: `obop-native` re-exports `TypedSpec`, `TypedField`, `PgType`, `IdType`, `IdDefault`, `EnumDef`, `DefaultForm`, `Identity` and `Gen`, and `ModelDef::with_typed` takes the spec; the manifest stays the declaration of a package); composite keys (`key = [...]`) and so the escaping of a single-field key (OR-47 (d)); the digest of the swap (OR-47 (c), the conversion package); the D57 unique index and the D78 indexes of a typed table; history, guards and roles on a typed table; the back office's messages for a malformed `json` or `text_list` value are not yet in the catalogues; and on memory and SQLite an identity column that is not the key (only PostgreSQL draws it).

## 4. Field kinds and their JSON

Values travel as JSON on REST and MCP, and as `key=value` text on the CLI (which converts `number`, `money` and `bool` using the metadata; a decimal, a `numeric` or an instant stays text, exactly as written; a `json` field takes the value as JSON, `meta='{"a":1}'`, and a bare word that is not JSON stays the text it is; a `text_list` field takes a JSON array, `tags='["a","b"]'`, and anything else is refused). The server validates every create and update (HTTP 400, `<model>.<field> must be <description>`); existing records are not re-validated.

| Kind | JSON | Notes and example |
|---|---|---|
| `text` | string | One line, at most 2,048 characters unless the field declares a `max_length` (up to 10,000; D90, OR-37 a). `"MBP-0042"` |
| `longtext` | string | Multi-line (the UI shows a text area), at most 100,000 characters unless the field declares a `max_length` (up to 1,000,000; D90, OR-37 a). `"line 1\nline 2"` |
| `number` | integer | No floats. Use it for counts, minutes, basis points. `1020`. May declare `min` and `max` (D90). |
| `money` | integer | Minor currency units, never a float or a numeric string. 12.34 EUR is `1234`. The package does not store a currency unless you add a field for it. May declare `min` and `max` in minor units (D90). |
| `date` | string `YYYY-MM-DD` | Must be a real calendar date (leap years honoured). `"2026-01-31"`. In a typed model (3.13) it is PostgreSQL's whole range, 4714-11-24 BC to 5874897-12-31, and `infinity` and `-infinity`: `"0044-03-15 BC"`, `"10000-01-01"`, `"infinity"`. |
| `datetime` | string, RFC 3339 | An instant with microsecond precision (D72). Input needs an explicit offset or `Z`: `"2026-03-29T03:30:00+02:00"`; a value without one, an impossible date, a leap second (`:60`), more than 6 fractional digits, a lower case `t` or `z`, and years outside 0001 to 9999 (after the offset is applied) are refused; in a typed model (3.13) the years are PostgreSQL's, 4714-11-24 BC to 294276-12-31 (`"0044-03-15T10:00:00Z BC"`, `"200000-07-01T12:00:00Z"`), and `infinity` and `-infinity` are values. It is stored and answered in UTC with six fractional digits, always: `"2026-03-29T01:30:00.000000Z"`, so the stored strings sort exactly as the instants do and two spellings of one instant are one value. Not a JSON number. |
| `decimal` | string | An exact decimal with declared `precision` and `scale` (D72), sent and answered as a canonical string with exactly `scale` fractional digits: `"12.3400"`, `"-0.05"`, `"7"` at scale 0; never a JSON number (a number, including `12`, is refused with `must be ... not a JSON number`). Input is digits with an optional minus sign and an optional point between digits; refused: `+`, exponents (`1e3`), `NaN`, hexadecimal, a decimal comma, thousands separators, spaces, `.5`, `5.`, more fractional digits than the scale (even zeros), and more digits than the precision. Fewer digits are padded (`"12.3"` is stored as `"12.30"`), `-0` is `0`. A field with `round` rounds extra digits only when imported, and then only within the input limits (80 characters and 38 significant digits in all: `round` does not lift them). The OpenAPI schema is `type: string` with a `pattern`; filters compare it as a number, so `"9.5" < "10.25"`. May declare `min` and `max` (D90), each a string or a whole number with at most `scale` fractional digits and within the precision: `min = "0.10"`, or `min = 0`, which is `0.00`; OpenAPI says them as `x-obop-minimum` and `x-obop-maximum`. |
| `bool` | `true`/`false` | |
| `select` | string | One of `options`. `"in_stock"` |
| `ref` | string | The id of an existing record of model `to`; a dangling id (or one the caller cannot see, 3.9) is refused. `"9f3c..."` |
| `sequence` | string | Assigned by the server, read-only. `"INV-2026-00042"` |
| `image` | string | The id (64 hex characters) of a stored picture. Upload with `POST /api/blobs?field=model.field` (raw body), then put the returned id in the field. PNG, JPEG, GIF and WebP only; re-encoded, EXIF removed; SVG refused (D60). Not allowed in public submit fields, and not on personal data when public. |
| `file` | string | The id of a stored file from a fixed allow-list (PDF, office documents, text, archives, images). Same upload route; sniffed, never served inline. |
| `numeric` | string | PostgreSQL's unconstrained `numeric` (D104 Decision 2, Q174; a package needs `layout = "typed"` only for the column, the kind itself is valid in every layout): every form PostgreSQL's input accepts (`" 1.50e1 "`, `"1_000"`, `"0x1F"`, `"NaN"`, `"Infinity"`), answered as PostgreSQL prints it, each value keeping its own scale (`"1.50"` stays `"1.50"`, `"1e2"` is `"100"`); never a JSON number. A filter, an order and a group read it as a number (`"10"` after `"2"`); the in-memory key is `obop_values::Decimal`, which holds at most 38 significant digits and no `NaN` or infinity, so a value outside it has no key on memory and SQLite (see 3.13, Not built). A uniqueness rule on a typed column of this kind is refused. |
| `json` | any JSON value | A `jsonb` value (D104 Decision 2, Q174). It has no sort key: a filter, an order, a group or an index on it is refused. In a typed model a JSON null is a value of its own and stays apart from an absent key (OR-47); in every other model null clears the field. A number inside the value is held as this process holds a JSON number (a 64-bit integer or float), so `1.50` inside a value arrives as `1.5` (3.13, Not built). |
| `text_list` | array of string or null | A `text[]` value (D104 Decision 2, Q174): the elements in their order, each null element in its place (OR-47). No sort key, as `json`. |

A `[model.public]` table may also set `server_read` (fields the web shop reads from a non-public model, e.g. discount codes) and `server_adjust` (numeric fields the shop changes atomically, e.g. `stock_quantity`); neither exposes the model to visitors (D61).

### 4.1 `list`, `search` and `delete`

`<model>.list` and `<model>.search` take the same optional input; `list` returns a bare array of rows (as before, with no input it returns every record in insertion order), `search` returns `{"rows": [...], "total": N}` where `total` counts the matches *before* `limit` and `offset`.

```json
{
  "filter": [ {"field": "stage", "op": "in", "value": ["new", "qualified"]},
              {"field": "expected_revenue_minor", "op": "gte", "value": 100000} ],
  "order":  [ {"field": "expected_revenue_minor", "dir": "desc"}, {"field": "title"} ],
  "limit": 50, "offset": 100
}
```

- `filter`: conditions `{field, op, value}`, ANDed (at most 50). Ops: `eq`, `ne`, `contains` (text and longtext only, case-insensitive substring, no wildcards), `in` (an array of at most 1000 values), `gt`, `gte`, `lt`, `lte` (not for `bool` or `ref`), `is_null` (`value` true, the default, or false). `ne` also matches records where the field is empty; the other ops never match an empty value. Values must have the field's kind (`number` and `money` as integers, `date` as `YYYY-MM-DD`, `decimal` as a string and `datetime` as RFC 3339 with an offset or `Z`, a `select` value must be an option, a `ref` is an id) and comparisons are typed: numbers numerically, decimals exactly (a filter value may have more digits than the field's scale: `price gt "9.995"` is fine), instants as points in time whatever offset they were written with, dates chronologically, selects in option order, text bytewise in a filter (`contains` ignores case). A NUL character (U+0000) in a text value of a filter is refused on every backend (`filter on M.f: text cannot contain NUL`): PostgreSQL cannot store or bind one. A stored `datetime` counts only in its canonical form `YYYY-MM-DDTHH:MM:SS.ffffffZ` (the only form the stores write); any other spelling, which can only come from data that bypassed validation, is read as empty in filters, order, buckets, aggregate groups and computed fields. Text in an `order` is sorted by Unicode collation, see `lang` below. `id` can be used as a field.
- `bucket` and `zone` on a condition (`date` and `datetime` fields, D72): `{"field": "booked_at", "op": "eq", "bucket": "month", "zone": "Europe/Berlin", "value": "2026-04"}` compares the *period* the field falls in, cut on the wall clock of the zone, with `value` the period's label: `day` and `week` (the Monday) are `YYYY-MM-DD`, `iso_week` is `YYYY-Www`, `month` is `YYYY-MM`, `quarter` is `YYYY-Qn` (`2026-Q2`), `year` is `YYYY`; labels sort in time order, so `gte` and `lt` work. `zone` is an IANA name (default the platform zone, `OBOP_ZONE`, UTC unless set) and only applies to a datetime. This is the explicit "date in zone" conversion: a date never compares with an instant otherwise (`booked_at eq "2026-03-29"` is an error). Weeks start on Monday.
- `order`: up to 5 `{field, dir}` with `dir` `asc` (default) or `desc`; empty values sort last in both directions (on PostgreSQL with the pushdown on under the database's text rules, as PostgreSQL puts NULLs: last ascending, first descending; see "On PostgreSQL" below); ties end at the record id, so the order does not depend on how the backend returned the records. Text and longtext fields sort by the Unicode collation algorithm with the CLDR tailoring of `lang` (`icu_collator`, compiled in): letters first (`a`, `A` and `á` tie), digit runs by value (`item 2` before `item 10`), then the exact text. German, Swedish, Finnish and Polish therefore sort `ä`, `å`, `ö` and `ł` as their dictionaries do, and the browser (`Intl.Collator` with `numeric` and base sensitivity) sorts the same way; both sides are tested on the same fixtures (`web/apps/backoffice/src/collation.fixtures.json`). Ids and refs sort bytewise, numbers, money and dates by value.
- *Paths* (D105 Decision 6): a field name of a `filter`, an `order` or an `aggregate` may be a path `r1.r2.f`: one to three `ref` fields, each of the model the one before refers to, then a field of the last model (`customer.region`, `invoice.customer.country`, `task.project.owner.name`). The value of the path is the field of the record the references lead to, as the caller may see it: a reference that is empty, dangling, of another model or to a record the caller may not see (that model's row rule, D58) makes the path empty for that row. The row itself stays, in every filter, order, count, group and sum; a hidden record never shows a field, and never counts. A path behaves exactly as a field of its kind (the ops, `bucket` and `zone`, the order with its empty values, `group_by`, the measures); `customer.id` is the id of the record at the end. The caller must be allowed to list every model on the way and read every reference and the last field in clear, or the answer is `unknown field <model>.<path>`, the answer for a name that is not there; a fourth reference is an error (`a path follows at most 3 references`), a computed field cannot end a path, and one call follows at most 8 distinct chains in all. A path is a read feature of `list` and `search`: it is not allowed in a computed expression, a row rule, a `fill_from` or an index, and the answer shows no row field for it. A path is answered only while `OBOP_QUERY_PUSHDOWN` is `on` (with it `off` or `shadow` a path is a field that does not exist, as the owner ruled on 2026-12-04, OR-52, Q199 of D105); then every backend answers, and PostgreSQL does each reference as a `LEFT JOIN` whose `ON` holds the target model's row rule, so the database and the evaluator (which follows the references hop by hop) give one answer. A path that ends at the key (`customer.id`) of a typed model whose key is a whole number is refused (`a path cannot end at the key of a model whose key is an integer`, Q254 of D105, OR-52); the number reading of such a key is not built. An older server answers a path with `unknown field`.
- *Totals over children* (D105 Decision 8, behind `OBOP_CHILD_TOTALS_IN_DATABASE`, off by default; off, a total counts every child, a sum of no child is `0` and nothing below applies): a total counts only the children the caller may see, in a read, in the row a write answers with and in a `ref_filter`, and a `sum` of no child is empty (`null`), as PostgreSQL's `sum` is; one that leaves 64 bits is empty too. With the pushdown on, a computed field of a `number` or `money` kind that is exactly `count(child)`, `sum(child.f)`, `min(child.f)` or `max(child.f)` (`f` a stored whole number), with or without a `where` made of comparisons of a stored field of the child with a literal, `&&`, `||`, `!` and `is_set`, is one correlated subquery over the children the caller may see, so a filter, an order or a group on it is one statement. In a `where`, an empty number is `0`, an empty text is `""`, text compares by code point, and a value of the wrong JSON type is empty. Any other total (arithmetic around the aggregate, a `where` of another form, a decimal, a computed `f`) is computed in memory over the children the caller may see, and a filter or an order on it is finished in memory.
- `lang`: a BCP-47 tag (`sv`, `de-AT`, at most 35 characters) that picks the collation; without it the language-neutral root order applies. An invalid tag is an error.
- `limit`: 1 to 5000 (default: no limit); `offset`: 0 or more.
- `after`, `total`, `updated_since` (`search` only, D78; `list` refuses them with `use_search`):
  - `search` with a `limit` and an `order` answers `{"rows": [...], "total": N, "next": "..."}`. `next` is `null` on the last page; pass it unchanged as `after`, with the same `filter`, `order` and `lang` and a `limit`, to read the page that follows. The pages are the order of the call, ties ending at the record id, so every record that exists and is visible throughout the walk and whose order keys do not change comes exactly once; a record that is inserted, deleted or changed during the walk may be missed or seen twice. A cursor lives 24 hours, only for the caller that got it (a person and that person's agent are different callers), only for the same request, and is sealed: anything else, a changed byte included, is `cursor_invalid` (400, one text, whichever check failed); an authentic cursor that is too old is `cursor_expired` (410); a text order key longer than 256 bytes at the end of a page is `cursor_key_too_long`. `after` needs a `limit` and cannot be used with `offset`.
  - `total`: `exact` (the default), `estimate` or `none`. On PostgreSQL with the pushdown on an exact total is exact up to 50,000 matches and above that the planner's estimate with `"total_is_estimate": true` (while `OBOP_QUERY_PAGING` is on); in memory a total is always exact. `none` answers `"total": null`.
  - `updated_since` (a model that tracks changes, D75): an instant such as `2026-10-25T15:40:00.000000Z`; the records changed at or after it, in the order `updated_at`, then id (an `order` is refused). When `next` is `null` the answer has `next_since`: the store's clock at the first page minus `OBOP_SYNC_OVERLAP_MS` (the database's clock on PostgreSQL, the clock the stamps of `updated_at` take; on memory and SQLite the store's own clock, the host clock made monotonic; never the application host's clock when the database has one); pass it as `updated_since` next time and upsert by id, because a delivery can repeat. Any other model answers `updated_since needs the system field updated_at, which this model does not have yet (D75)`. `include_deleted` (tombstones) is not built and is refused.
  - Every row of a search, past the 5000 of a page: REST answers `application/x-ndjson` to `POST /api/{model}/search` with `Accept: application/x-ndjson` (one row per line, a last line `{"_stream_end": N, "denied": [..]}` (with `"next_since"` after an `updated_since` read) or `{"_stream_error": ..., "resume": CURSOR}`; `limit` is the page size, default 1000), and `obop call MODEL search ... --all` prints the same rows and the end line; a page that fails there ends the command with the error on stderr and a non-zero exit and no end line, so output without `_stream_end` is incomplete. MCP keeps pages: follow `next`.
  - While `OBOP_QUERY_PAGING` is on (see DEPLOY): an `offset` above 10000 is `offset_too_large`, a call without `limit` on a model of more than 20000 records is `limit_required`, and a call with `limit` or `offset` is ordered by `order` and then the id.
- Unknown keys, ops or malformed values are an error (HTTP 400, for example `unknown op "like" (use eq, ne, contains, in, gt, gte, lt, lte, is_null)`).
- Filtering and ordering happen before masking and withholding, so they are restricted to fields the caller can read in clear: a field the caller's groups do not include, a secret field, and for an agent any personal-data or sensitive field (which it sees only as a token or not at all) are refused with exactly the error of a field that does not exist, `unknown field <model>.<name>`. A search can therefore not be used to guess values the caller may not see.

- `aggregate` (`search` only): returns groups and totals computed on the server instead of rows, so a pivot, a chart, a board's column counts or a dashboard tile never needs the table in the browser. `{"filter": [...], "aggregate": {"group_by": ["state", {"field": "due", "bucket": "month"}], "measures": [{"op": "count"}, {"op": "sum", "field": "amount_minor"}]}}` answers `{"rows": [], "total": N, "groups": [{"key": {"state": "won", "due": "2026-10"}, "count": 3, "measures": {"sum:amount_minor": 4500}}]}`. `total` is the number of records the filter matches. `group_by` takes at most 2 fields (text, select, bool, ref, number, money, decimal; a date or datetime must carry a `bucket`: `day`, `week` (the Monday), `iso_week`, `month`, `quarter` or `year`, and a datetime may carry a `zone`, an IANA name, default the platform zone, so `{"field": "booked_at", "bucket": "month", "zone": "Europe/Berlin"}` puts `2026-03-31T22:30:00Z` in `2026-04`); an empty value groups as `null`. `measures` takes at most 8 entries: `count`, `{"op": "count", "field": "f"}` (the records where `f` is not empty, answered as `count:f`), and `sum`, `min`, `max` of a number, money or decimal field, and `avg` of a decimal field (a sum of nothing is 0, a min or max or avg of nothing is `null`; a sum that does not fit 64 bits is an error). A decimal measure is an exact decimal string: `sum`, `min` and `max` are exact in whole units of the field's scale (128 bits), and `avg` is the exact sum divided by the number of values and rounded once to the measure's `scale` (default: the field's, 0 to 12) with its `round` (`half_even` by default, `half_up` or `down`): `{"op": "avg", "field": "price", "scale": 4, "round": "half_up"}`. Groups come ordered by their keys (select option order, text by the `lang` collation, empty last). It takes `filter` and `lang`, not `order`, `limit` or `offset`, and is refused by `list`. Every field it names obeys the same access rules as filter and order: one the caller cannot read in clear answers `unknown field <model>.<name>`, so no group, count or sum can leak a value. It is computed in one streaming pass over the model's records (`Backend::scan`: a record at a time on memory, SQLite and PostgreSQL), so time is linear in the records and memory is `groups * measures`; more than 10,000 groups is an error that asks for a narrower filter, never a silent cut. Under obop's own rules the groups and measures are computed by obop, not in SQL, on every backend; with the pushdown on (below), a PostgreSQL store selects the records it reads, with the filter and the caller's row rule in the query. *Under the database's rules* (D105, built in Q7: PostgreSQL with `OBOP_QUERY_PUSHDOWN=on` and `OBOP_QUERY_COLLATION` not `obop`) the aggregate is one `GROUP BY` statement and answers what PostgreSQL's own aggregates answer: `sum` never overflows and is `null` over no value, its scale is the largest scale of its values, and a sum of whole numbers is a JSON number while it fits 64 bits and a string with all its digits beyond that (the owner's ruling of 2026-12-02, OR-48); `avg` also takes number and money fields, is PostgreSQL's quotient at the scale of its division (`avg` of `1, 2` is `"1.5000000000000000"`) or, with a `scale`, `round(avg, scale)` (the default `round` is `half_up`; `down` is `trunc`; `half_even` rounds the exact quotient once; a `round` with no `scale` rounds to 0 places), and is always a string; `min` and `max` also take date, datetime, text (under the collation) and select fields and answer a date as `YYYY-MM-DD`, an instant as it is stored, text as it is, a select as its option and a decimal with its own scale (PostgreSQL's plain `min` and `max`); a decimal key groups the values that are equal (`1.5` and `1.50` are one group) and is written at the largest scale in the group; `count` of a field is `0` over no value. A date bucket is `date_trunc` of the date, a datetime bucket is `date_trunc` in the named zone with the zone bound as a value (a zone obop's list lacks, such as the POSIX `UTC+3`, is refused before it reaches the database; one the database lacks is refused by name; the platform zone is checked at start). The statement may run up to 15 s (the aggregate time class); other queries keep their limit. An aggregate whose filter, row rule, keys and measures all lower is one statement (counted as `push`); one with a computed field among its keys or measures, or a condition the database cannot check exactly, reads the matching records and groups them in memory with the same answers (`finish`). The new measures are refused under obop's own rules with the error they always had.

- On PostgreSQL (D76, RATIFIED by OR-42): with `OBOP_QUERY_PUSHDOWN=on` (the default is `off`; docs/DEPLOY.md), a PostgreSQL store evaluates `filter`, `order`, `limit`, `offset` and the caller's row rule in the database, with one statement whose rule is default-deny, and every returned row is checked again by the access gate; what the database cannot evaluate exactly (a computed field, a `bucket`) is finished in memory over at most `OBOP_QUERY_CANDIDATE_CAP` records, and more is an error that asks for a narrower filter, never a cut. Under the database's text rules (`OBOP_QUERY_COLLATION` other than `obop`; the default follows the database's own collation) text and long-text order, text ranges and `contains` follow the database's collation and `ILIKE`, `lang` is ignored, and empty values sort as PostgreSQL puts NULLs: last in an ascending key, first in a descending one. So one query can answer in a different order on PostgreSQL than on memory or SQLite. With `obop`, with the switch `off`, and on memory and SQLite, the rules above apply unchanged. The errors and the access rules are the same either way.

`<model>.delete` takes `{"id": ...}` and returns `{"id": ...}`. It needs the model's `write_group`; an agent only gets an approval plan. It is refused while another record has a `ref` to the record: `cannot delete party P: still referenced by accounting_move (3): id1, id2, id3; sale_order (1): id4` (the first five ids of each model). Proposed (D89, not built): a `ref` field may declare `on_delete = "cascade"` or `"set_null"`; a refusal then names only the referring records that the caller may list, with status 409 and the code `delete_blocked`. Until D89 is built the sentence above is the behaviour.

Conventions the bundled packages follow: refs are named `<thing>_id`; time of day is a `number` of minutes since midnight (540 is 09:00) next to a `date`; rates are `number`s in basis points (2000 is 20.00 percent); numbers such as invoice numbers are `sequence` fields; yes/no with more than two states is a `select`.

## 5. Data classes, personal data and permission groups

### Which class

A data class tags a field for masking, export and retention (CONVENTIONS section 5, D40, D41). Pick the strictest that fits; a value from which a protected value can be recomputed carries the strictest class of its inputs.

| Class | Use for | Examples |
|---|---|---|
| `none` | Not personal and not otherwise sensitive. Must be written explicitly. | Product code, state, quantity, own price |
| `public_directory` | Directory data every internal user may see. | Employee name, work email, job title, blog author |
| `internal` | Business data about people and work. The default choice for a person's name, email or address in operations. | Ticket requester email, holder, technician, signer name, site address |
| `confidential_hr` | Personal employment facts that are not money. | Contract type, home address, national id, birth date |
| `special_category` | GDPR Art. 9: health, union, work permit, biometrics. | Sick-leave flag |
| `financial` | Money owed to, paid to or held for a named person or counterparty; bank accounts; payment references. | Salary, IBAN, expense amount, bank statement lines |
| `secret` | Credentials and keys; write-only. | API keys, webhook secrets |

`confidential_hr`, `special_category` and `financial` are the sensitive classes: they are withheld from agents and non-local AI routes by default and get stricter handling. A class is not a permission group; use `group` on the field to restrict who sees it.

### Assigning groups to people (D69)

The permission groups your module names (on models, fields and actions, and `see_all`) are exactly the groups an administrator can give to a person: Customize > Security > People lists every group of every installed module, and `obop admin groups USER --groups a,b` and `POST /api/auth/users/{name}/groups` accept only those. Install the module first; a group no module declares is refused. People shows each app's groups as No access, User and Manager (the base group, and the base group together with the manage group); the app's other groups sit under "More access" and groups no app owns under "Other access", and "Show technical names" shows the identifiers. Removing a module does not take its group from people who hold it (they keep it until an administrator changes it), but it can no longer be given to anyone else.

`personal_data = true` marks a field as about an identifiable person; it drives access and erasure requests (D33). A personal-data field may never be `none` (the gate refuses it). A field can be sensitive without being personal data (a company's bank balance is `financial`, not personal).

### Groups

A group is just a name `module.role`; it exists as soon as something refers to it. Conventions: `<id>.user` (day-to-day), `<id>.manager` (configuration and approvals); add a third group (`approver`, `finance`, `special_reader`) only when a separation of duty is real: someone who enters a thing must not be the person who releases it. The administrator group `platform.admin` satisfies every check for a human; an agent token only has the concrete groups listed in its scopes, and can only narrow its owner's groups.

Three places take a group:

1. Model `read_group` / `write_group`: read (`get`, `list`, `search`) and write (`create`, `update`, `delete`).
2. Field `group` (default: the model's read group): who sees the field. A field the principal cannot read is not described to it in `/api/meta`.
3. Action `group` (default: the model's write group): who may run the step. This is how you require a stricter group for posting, paying, closing.

## 6. Workflow actions and approvals

An action is the only custom behaviour X1 offers: a guarded assignment `field := to` valid when `field == from`. Chain actions on one `state` select to build a workflow; you may declare several actions with different `from` values (for example `refund` from `paid` and `refund_delivered` from `delivered`), and several actions can lead to the same state. Action names must be unique per model, so use distinct names for the two refunds.

What the dispatcher does with `approval = true`:

- A **human** who holds the action's group runs it directly and it takes effect at once.
- An **agent** (a principal made by `agent-token`, or an MCP client) that calls it gets `ApprovalRequired { plan_id }`; nothing changes. A human reviews and approves the plan (`POST /api/approve/{plan_id}`, or the approval prompt in the UI), and only then the action runs, as the human.
- Agents may run actions without `approval` directly, within their scopes.

Mark `approval = true` on anything irreversible or money-moving: posting to a ledger, paying, refunding, sending to customers, publishing publicly, closing a period, retiring an asset. Reversible bookkeeping steps (assign, schedule, handle) normally do not need it.

What actions cannot do: set more than one state field, notify or call out (effects, 3.8, change records in the same database only). When an action runs it also checks that the record has every `required` field set (the error names the field, for example `helpdesk_ticket.subject is required and must be set before state can change to "in_progress"`).

### 6.1 Governed fields: actions are the only way to move a state (D48)

A field that is the `field` of at least one action is *governed*. The generic `create` and `update` cannot set it freely, so the stricter group and the `approval` flag of an action cannot be bypassed:

- **create**: leave a governed field out (it becomes the first option of its select) or send exactly the first option. Anything else is refused: `helpdesk_ticket.state starts as "open" when a record is created; it moves on through the model's actions`. A value that is not an option at all gets the ordinary `must be one of: ...`.
- **update**: setting a governed field to the value it already has is not a change. Changing it from `a` to `b` is accepted only as an implicit run of a declared action: there must be an action on that field with `to = b` and `from` unset or `= a`, and the caller must hold *that action's* group. If the action has `approval = true`, an agent's update returns the usual approval plan (`202`, `plan_id`), and a human who holds the action's group approves it; the action then really runs (side effects such as the invoice number included). The update is also proposed when an action that this one starts through a `set_state` effect, at any depth, needs approval, and whoever approves it holds the groups that a call of the action asks of them (3.8). A caller who is not shown the field in clear (D40: masked for an agent, or of a group the caller lacks) does not move it through `update` or `bulk_upsert`: the agent's token for it, or an empty value where it is shown the field masked, leaves it as it is, any other value is refused without being compared, no refusal names the state, and the move is made by calling the action. For everyone else a change with no such action is refused and says where the record can go: `helpdesk_ticket.state cannot change from "open" to "closed"; from "open" it can only go to: in_progress`, or `... no transition leaves "closed"`. A caller without the group is told which action and group: `... moving from "draft" to "posted" is the post action, which needs the accounting.approver group`.
- Other fields of the same `update` are edits of the record as it was. They are validated as before and written first; the action then runs on the record as edited, in the same unit of work. A refusal of any part (a field, an assertion of the action, a record that is frozen) stores nothing and takes no number, so a mixed update applies completely or not at all. An update that moves two governed fields runs both actions in that one unit. The record's required fields must be set for a transition to run.
- The edits are judged against the record before the move. A field that is fixed while the record is frozen cannot be changed by the same update that takes the record out of the frozen state: send the move first and the correction in a second call. The one field that can come with the move is a field the action needs (`needs`): it travels with the action, which writes it if the exit names it (`may_change`). A field the exit names that the action does not need is an edit like any other and is refused.
- Only an action that is generic all the way shares the unit. An action that a built-in module wraps or binds to a handler of its own reads and writes the store itself, so it is run by itself, as a call of the action runs it. An update that would mix such a move with another changed field, or with another move, is refused before anything is written and says to send the move by itself. A form that sends the whole record with nothing changed but the governed field is the move by itself; a null for a field the record never had is no change. Where an agent's call needs approval, no plan is made for such a mixed update: the agent is refused at once, and for that answer every other field it sent counts, changed or not, so that the answer does not tell whether a value equals the stored one (K63: a field the agent sent in clear although it is shown it masked counts as changed whatever its value, in the call and, since the plan keeps that list, when a person approves the plan later). Today these are `sign_request.send`, the actions of `ecommerce_order` that move money (`cancel`, `mark_paid`, `refund`, `refund_delivered`) and the actions of `connection`. An `update` that a built-in module wrote by hand takes no move at all: it knows nothing of the action and writes the store itself, so whichever of the two ran first would stay stored when the other refused. Such a call is refused and names the action to call. Nothing shipped is refused by this: of the three updates written by hand, `egress_policy` and `setting` have no governed field, and `device.update` has a guard of its own that takes only `name`.
- An action in the unit of an update may write as many records as when it is called by itself (the cap of 500); what the update wrote before it does not count.
- When several actions lead to the same state the caller uses one it may run (an exact `from` before an open one). This is how the UI's kanban drag and status-bar clicks keep working: they send `update` with the new state, and succeed exactly when the person could have pressed the corresponding action button.
- A proposal is checked again when it is approved, because the record may have changed since.
- Data written outside the commands (seeds, imports straight into the store) is not checked.

The built-in modules follow the same rule: `lead.stage` (actions `qualify`, `mark_won`, `mark_lost`, `reopen`), `sale_order.state` (`confirm`, `cancel`, `reset_to_draft`) and `invoice.state` (`post`, needing `invoicing.manager` and approval, and `cancel`).

### 6.2 A refusal the caller may repeat: `incomplete`

Most refusals are for good: repeating the call gets the same answer. The code `incomplete` (HTTP 409, no `Retry-After`; body `{"error": "...", "code": "incomplete", "hint": "..."}`) says the opposite: the call needs records that have not all arrived yet, nothing was changed, and the same call can be repeated until they have. The built-in module `mileage` returns it for `end` on a trip whose points are still on their way (docs/spec/mobile.md 5.3 and 8.6), and only while more points could still arrive: fewer points are stored than the device said and none beyond its last `seq`. If what is missing was lost and will never arrive, the caller repeats the call with the counts corrected to what exists (the hint says so). When no point that arrives could make the numbers fit (more points than said, or a `seq` beyond the last one), the refusal is a plain 400 for good that names the values to use instead. A client tells `incomplete` from a refusal for good by the code alone: a refusal without it, such as a wrong state or a trip with no distance, is a plain 400 and is final. `@obop/client` does not repeat anything itself; its `isSafeToRetry` says a 409 may be repeated only with this code, and the caller's outbox does the repeating. Only built-in modules can return it today; a package assertion cannot name a code (ISSUES M1). The row is in `obop_commands::errors::TABLE` (origin D87), and the table test lists it.

The code `rate_limited` (HTTP 429, `Retry-After: 60`, body `{"error": "...", "code": "rate_limited", "hint": "..."}`, origin D70) is the other answer that can be repeated: a person started more bulk calls (`bulk_create`, `bulk_upsert`, `bulk_delete`) in a minute than `OBOP_BULK_PER_MINUTE` allows (default 12), and nothing was changed. A repeat of a call that was already answered (the same person, model, `idempotency_key` and rows, inside 24 hours) is looked up before the counter: it returns the first answer and uses none of the budget, so a retry is never refused for the limit. `@obop/client` does not repeat it itself: `isSafeToRetry` says a 429 may be repeated, `retryDelayMs` gives the wait from `Retry-After`, and the caller's outbox does the repeating.

## 7. Refs, dependencies, installing, upgrading, removing

- A `ref` to a model in your own package is verified when the file is parsed. A ref to any other model (built-in `party`, `product`, `sale_order`, `invoice`; or another package's) needs that model to exist at install time and the module that owns it among your dependencies. Built-in module ids to use: `base` (party), `product`, `sales` (sale_order), `invoicing` (invoice), `crm`. Packages: their own id (`hr` for `hr_employee`).
- **A plan comes first (D55).** Every install and upgrade computes a plan before it changes anything: is the core right, is every dependency present at a version that satisfies its requirement (built-ins against the core, installed packages, marketplace packages), in what order must modules be installed. `module_plan.preview` returns it (give `id` for a marketplace package or `manifest` for an uploaded file); the Modules page shows it in a dialog; `obop modules plan FILE|ID` prints it. It is read-only and an agent may call it.
- **Dependencies come with the module.** A dependency that is not installed but is in the marketplace is installed first, transitively, in dependency order; one that is installed at a version that fits is skipped; one that is installed but too old is upgraded when the marketplace has a version that fits. Cycles, a missing dependency, a core mismatch or a conflict are **blockers**: the plan lists them and nothing is installed.
- **Install** (`marketplace_listing.install`, `module.install`, `obop modules install`) applies the plan as one operation: validate, run the gate, check collisions, register, store. Every step records who installed it and when. If a step fails the earlier steps are undone and the error says so. An agent proposes the whole plan; one human approval runs it once. `without_dependencies: true` is refused.
- **Update (D63)**: an installed package is updated to a **higher** `version` that the marketplace offers (`module.upgrade ID`, `module.upgrade_all`, `obop modules update ID|update-all`, Customize, Modules, Updates) or that you upload (a file with the same `id`). The plan shows the release notes, what changes in the models, the data steps that will run, and which installed modules depend on this one with the range each supports. It is applied as **one atomic batch**: the data steps and the new package record are written together, so a failure or a record changed meanwhile leaves everything as it was. It holds the cross-process lock of D59, so two server processes cannot update at once.
  - **Additive changes** (a new model, an optional field, a select option, an action) need nothing: records keep their data and the new parts start empty.
  - **Changes shown but never blocking**: new or changed limits and formats of a field (`field_limits`, D90; values already stored are not re-checked, but the plan counts them: the change says how many of the stored records hold a value outside the new limits and, for a text, how long the longest stored value is, and a warning names each field that has such values, K46 and U18) and a field that becomes `readonly` or computed (`field_readonly`, U23: a create or update that names it is refused from then on with `readonly_field`, so callers that wrote it must stop).
  - **Breaking changes** are refused with a readable message unless the new version declares a step for them (section 7.1): a removed field, a retyped field (never convertible: add a new field and move the data yourself), a removed select option, a removed model, a `decimal` whose `scale` changed or whose `precision` got smaller (step `reformat_field`), and a new or newly required field while records exist.
  - An update is blocked when an installed module supports a range of this one that the new version leaves (`projects` 2.0.0 while `timesheets` needs `<1`).
  - **Rollback** (`module.rollback ID`, Versions tab) puts back the version before the last update, one level deep. Renames are reversed; fields the update added stay in the database and the older version ignores them. It is refused when the update deleted or rewrote data (a `drop_field` or `reformat_field` step: restore the backup instead), when the old version no longer fits the core or its dependencies, or when it would leave a dependent's range.
  - Agents may only propose `module.upgrade`, `module.upgrade_all` and `module.rollback`; each is audited in `security_event` (`module_update`, `module_rollback`, with the data steps named).

### 7.1 `[[migration]]`: declarative data steps (D63)

```toml
[[migration]]
from = "<0.2.0"            # the installed versions this step applies to (a range, required)
op = "rename_field"        # rename_field | set_default | drop_field | reformat_field | fill_from | link_by_name
model = "assets_asset"
field = "plate"            # old name (rename), the field filled (set_default), the field dropped
to = "registration"        # rename_field only: a field of this version
description = "optional sentence for the plan"

[[migration]]
from = "<0.2.0"
op = "set_default"         # writes `value` into every record where the field is empty
model = "assets_asset"
field = "tier"
value = "standard"         # text, whole number, true/false; a select value must be an option

[[migration]]
from = "<0.2.0"
op = "drop_field"          # deletes the values of a field this version no longer has
model = "assets_asset"
field = "notes"
confirm = true             # required: the values are deleted and the step cannot be rolled back

[[migration]]
from = "<0.2.0"
op = "reformat_field"      # rewrites the stored values of a decimal or datetime field
model = "ledger_entry"
field = "amount"           # a decimal whose scale or precision changed in this version

[[migration]]
from = "<0.3.1"
op = "fill_from"           # copies a value through a ref into the records where the field is empty
model = "manufacturing_order"
field = "product_id"
source = "bom_id.product_id"   # a ref of this model and a field of the record it points at

[[migration]]
from = "<0.4.1"
op = "link_by_name"        # sets an empty ref from a text field that names its record
model = "hr_department"
field = "head_id"          # a ref field of this version
source = "head"            # a text field of this model, matched against the target's `name`
```

`fill_from` gives the records made before a field had its `fill_from` the value a new record gets: for each record whose field is empty and whose ref is set, the field of the record the ref points at, when that is not empty; a value already there is kept. The kinds must be the same (a ref to the same model). `link_by_name` sets an empty ref to the one record of the target model whose `name` equals the text field (both trimmed, exact); a name that no record has, or that several records have, links nothing, so nothing is guessed, and the text stays. Both only fill what is empty, so they need no undo and a rollback leaves the values. They need a core that knows them (obop after 0.2.2 of 2026-11-17); an older core refuses the package as having an unknown op.

`reformat_field` rewrites each stored value of the field in the form of its **current** shape, so that a value has one spelling again after `scale` or `precision` of a `decimal` changed (a unique field, a filter on the exact text and the sums all rely on that). A wider scale pads (`12.50` becomes `12.5000`). Digits that a smaller scale would cut are rounded with the field's `round` mode; without one the update stops and names the record, because the package did not say how to round. A value that no longer fits a smaller precision stops it too. Without the step such a change is a breaking one and the update is refused with a message that gives the step to declare. The step cannot be rolled back (restore the backup). A `rename_field` into a `decimal` or `datetime` field writes the value in that field's canonical text and refuses, naming the record, one that is not a decimal or an instant. Either step refuses the update, naming both records, when two records would end up with one value in a `unique` field (a rounding `reformat_field`, or a rename that writes canonical text, can do that). A `computed` decimal stores nothing, so changing its `scale` or `precision` needs no step and `reformat_field` refuses a computed field. Installing a package again after an uninstall (the data stays) over records that are not in the form of the new `decimal` or `datetime` shape is refused, naming the record: install the version that wrote them, then update with a `reformat_field` step.

Steps are checked when the package is read (the model and fields must exist in this version, the value must fit the field kind) and run in declaration order, inside the same atomic batch as the update. Each record is changed with a compare-and-set on the value that was read, so an edit made by a user meanwhile makes the whole batch fail cleanly and it is retried against the fresh data. With no records in a model, none of its changes can leave anything invalid, so nothing is refused for it.

**Ledger and backup (D73).** Every step that runs writes a row of the migration ledger (`obop_migration`, kind `package`: the operation, a SHA-256 of what it names, who, when, the backup) in that same batch, and `obop migrate status` shows it. An update with at least one step takes a verified backup into `OBOP_BACKUP_DIR` first, and so does the rollback of a rename; on PostgreSQL the update is refused, with nothing changed, when no directory is set (`OBOP_MIGRATION_GATES=relaxed` accepts that you take your own). An update with no steps (new models, optional fields, options, actions) rewrites no records and needs none of this.
- **Uninstall** (`obop modules uninstall ID`, Customize, or `module.uninstall`; an administrator only) removes the commands and the models from the app; the **data stays** in the database, and installing the module again brings every record back. A module cannot be uninstalled while another installed package depends on it; the error names the dependents, directly and through others.
- A package that no longer fits the running core (after the instance was upgraded) still loads, so its data stays reachable; the Modules page marks it incompatible.
- Install, upgrade and uninstall are `platform.admin` commands that agents may only propose.

## 8. Testing and publishing

### Test a package

- `cargo run -- modules install FILE --db sqlite:///path/x.db` runs exactly the checks of an upload: parse, validation, the D41 gate, dependencies, refs. It prints the models and groups it created, or the error. Use a throwaway database; install dependencies first with `modules install-from ID` (for bundled packages).
- `cargo run -- modules check [--catalog] FILE...` needs no database: it parses each file (every key of section 3.1), runs the D41 gate, and applies the install rules that need no database: the id is not a built-in module, every dependency is a built-in module or a bundled package, every range is satisfiable by what exists (built-ins against the core version, bundled packages against their versions), no cycle, and every `ref` to a model outside the package points at a model of the dependencies. A `requires_core` the running core does not meet is a warning for a file you are preparing and an error with `--catalog`, which also demands what the bundled catalogue and the marketplace require (`license`, `requires_core`). It prints `ok  FILE`, `warn  FILE: ...` and `FAIL  FILE: <error>`, and exits non-zero if any file fails. `cargo run -- modules check` without files runs the gate over the linked built-in modules.
- `cargo run -- modules list` shows every module with version, licence, core requirement and source; `modules tree [ID]` prints the dependency tree of a module (a marketplace id works too) or of every installed package; `modules plan FILE|ID` prints the install plan without installing.
- Customize app, **Module builder**: define models, fields (name, description, kind, options, target), and actions in a form; it writes the `obop.toml` for you and installs it. Customize, Modules, Marketplace, **Upload your own package** accepts any `.toml` file (or pasted text), shows the error or the plan as you go, and installs through the same plan dialog as the marketplace.
- To exercise a package like the bundled ones, copy the pattern of the `bundled_packages` tests in `crates/obop/src/lib.rs`: install through the real installer, create a record per model from the metadata, run every action in and out of order, check agents are only given a proposal for approval actions.
- Try as an ordinary user: `echo "a-long-password" | cargo run -- admin create alice --groups assets.user --db sqlite:///path/x.db`, then log in and see which fields and buttons appear.

### Publish

The marketplace is a static host. Serve over HTTP or HTTPS:

```
index.json                 [{"id":"assets","name":"Assets","version":"0.1.0","description":"...","author":"Example Ltd",
                             "summary":"...","license":"Apache-2.0","requires_core":"^0.2","maturity":"beta",
                             "categories":["productivity"],"keywords":["assets"],
                             "dependencies":{"base":"^0.2"}}, ...]
packages/assets.toml       the obop.toml of each package listed
```

`index.json` is an array of objects with `id`, `name`, `version`, `description` and optional `author`. Since D55 a listing may also carry the catalogue metadata of the manifest, so the Modules page can show cards, badges, compatibility and dependencies without fetching every manifest: `summary`, `authors` (array), `license`, `homepage`, `repository`, `documentation`, `support`, `keywords` (array), `categories` (array), `icon`, `requires_core`, `maturity`, `dependencies` and `supported_modules` (objects, module id to requirement), and `launcher` (boolean). `dependencies` are required for installation; `supported_modules` and `launcher` describe optional interoperability and app visibility only. Every key after `author` is optional and unknown keys are ignored, so an index written before D55 keeps working (its modules show without badges). An entry whose `id`, `version` or any requirement does not parse is left out rather than failing the whole catalogue. The manifest remains the authority: an install fetches it and checks it exactly as an upload, and for a marketplace package `license` and `requires_core` must be declared in the manifest itself. Package ids may contain only lowercase letters, digits and `_` (anything else is refused before a request is made). Point an instance at it with the environment variable `OBOP_MARKETPLACE_URL=https://host/path` (no trailing slash needed). The instance shows the bundled catalogue first and your host after it; if the same id exists in both, the bundled one wins. Every download is validated exactly like an upload, and responses are limited to 1 MiB. The bundled catalogue itself is `packages/*.toml`, compiled into the binary by `crates/kernel/obop-pkg-catalog/src/marketplace.rs`. Package signing is not built (D45); there are no paid listings (OR-3, D81).

## 9. Packages as data: the dashboards widget schema

The `dashboards` package stores dashboards as records so a UI can render them later; it never runs a query itself and does not check that the model or fields named in a widget exist.

`dashboards_dashboard`: `title` (required), `owner` (required, name; personal data), `description`, `shared` (bool), `position` (number; lower first).

`dashboards_widget`:

| Field | Kind | Meaning |
|---|---|---|
| `dashboard_id` | ref `dashboards_dashboard`, required | The dashboard the tile sits on. |
| `title` | text, required | Tile title. |
| `kind` | select, required: `kpi`, `bar`, `line`, `pie`, `table` | How the tile is drawn. |
| `model_name` | text, required | Model to read, as in `/api/meta`, for example `sale_order`. |
| `measure_field` | text | Number or money field to aggregate; empty when counting. |
| `aggregate` | select, required: `count`, `sum` | How records are combined. `sum` needs `measure_field`. |
| `group_by` | text | Field to split by (a select, ref or date field), for `bar`, `line`, `pie` and `table`; empty for a single `kpi` value. |
| `period` | select: `day`, `week`, `iso_week`, `month`, `year` | dashboards 0.4.0 (K1): when `group_by` is a date or a date and time, the period its values are counted per (in the instance's zone, as the server buckets them); empty means `month`. |
| `filter` | longtext | A JSON object of field name to exact value, for example `{"state":"paid"}`; empty means all records. Only equality is defined. |
| `position` | number | Order of the tile on the dashboard; lower first. |

## 10. Limitations

These limits apply to declarative X1 packages. A separate [extension command](PACKAGE-EXTENSIONS.md) can validate a number or send a webhook on request.

- **Computed fields are small on purpose.** Integers, exact decimals, text, booleans and instants; sums, counts, minimums and maximums over child records; no floats, no date or instant arithmetic (an SLA "elapsed" cannot be computed: there is no difference of two instants yet), no function that turns an instant into a date in a zone (use a filter or aggregate `bucket` with a `zone`), no aggregate over grandchildren, no joins. They are computed when read, so they cost a look at the children, cannot be indexed, and sorting by one reads every row unless the field is exactly one count, sum, minimum or maximum of the children (below). While `OBOP_CHILD_TOTALS_IN_DATABASE` is on, a total counts the children the caller may see (3.9, D105 Decision 8); an assertion, a guard, an effect and a delete rule read every child.
- **Sequences are numbered under the write lock.** The counter is transactional, so numbers are gapless against failures and parallel calls (the dispatcher holds one lock for writes of models with rules, and with several server processes on one database that lock is the database's own, D59). A gapless series can still have a hole if somebody edits the database by hand. Existing records are numbered only by `obop sequences backfill`.
- **Uniqueness is global per model** (optionally scoped by `unique_with`); it is enforced on every command write and by a database index where one can be created, not on seeds or imports, and it reveals that a value exists. Case is significant.
- **Row-level access is by whole record**, in the command layer; see 3.9. While `OBOP_CHILD_TOTALS_IN_DATABASE` is on, it hides a child from a computed total in a read (`get`, `list`, `search`, the row a write answers with and a `ref_filter` count the children the caller may see; an assertion, a guard, an effect and a delete rule read every child, because a rule of the data must not depend on who writes), as it hides a record from the `aggregate` option of `search`; it does not apply to the public site layer (D50, its own whitelist), and does not apply to data written outside the commands.
- **Effects change records in the same database only.** They do not send email, call a payment provider or run on a schedule; the email, sign, eCommerce and POS packages record what happened or should happen. Effects need the caller to hold the groups of everything they touch (so confirming a sale needs `invoicing.user`, receiving a purchase `inventory.user`); at most 12 per action, 500 records per operation, 4 nested actions; an effect cannot set a governed field except through its action, and plain create and update never run effects. An effect also runs none of the guards and wrappers that a module puts on a command, also for the action of a `set_state` effect; some records are closed to effects for that reason (3.8).
- **Governed state, but not locked records.** A state field is protected (section 6.1), but every other field of a posted or signed record can still be edited by anyone who holds the `write_group`; "immutable once posted" is not enforced (a numbered record cannot be deleted, though, and a posted invoice keeps its lines only by convention). Data written outside the commands bypasses the rules.
- **Delete is plain**: `delete` removes the record for good and refuses while another record refers to it through a `ref` (the error lists the referencing models, counts and up to five ids of records the caller can see) or while it holds a gapless number. There is no cascade, no soft delete and no tombstone; the check sees only models that are installed now. Personal-data erasure still uses the dedicated `erase` command of the owning module (`party.erase`), which anonymises in place and keeps the references valid; `delete` is not a substitute for it. Validation across records is limited to assertions on actions and `[model.no_overlap]`; model rules (D88, first slice) read the record's own fields. Proposed (D88 and D89, not built): a rule that reads a parent record, and `on_delete` with `cascade` and `set_null`.
- **Migrations are declarative and limited** (section 7.1: rename, set a default, drop, reformat a decimal or datetime field). Turning a free text field into a `sequence`, or adding `own` to a model, does not touch old records.
- **Search is evaluated in memory**: `list`/`search` filter, sort and page on the server (section 4.1), but the server reads the model's records from the store to do it, on all three backends, so a very large table is slow; no index speeds up a filter or a sort and there is no full-text search; grouping and totals (`aggregate`, section 4.1) are also computed by reading the model's records. Filtering and sorting on a field the caller cannot read in clear (not permitted, withheld, or masked for an agent) is refused.
- Limits: 256 KiB for the whole document including its translations, 50 models, 200 fields per package; no floats; one state field per action; at most 50 filter conditions, 5 order keys and 5000 rows per call.

## 11. FAQ

**Why must I write `class = "none"`?** So every field has been looked at. The D41 gate refuses a field with no class; "not personal" is a statement you make on purpose.

**My field holds a person's name; which class?** `public_directory` if every employee may see it (an author or a department head), otherwise `internal`, plus `personal_data = true`. Pay or bank data: `financial`. Health, union: `special_category`.

**Why does an agent get "approval required"?** The action has `approval = true`. That is by design: agents draft, humans commit (D18).

**Can I make two different transitions to the same state?** Yes, with two actions with different names and `from` values.

**Can an action have several `from` states?** No; declare one action per `from`. Leave `from` out only if the step is valid from anywhere.

**Can a ref be optional?** Yes; only `required = true` forces it. A self-ref cannot be required.

**How do I store a currency?** Add a `text` field (`currency = "EUR"`) next to the `money` fields. Amounts are integers in minor units (cents).

**How do I model a time of day?** A `date` plus `number` fields of minutes since midnight, as `planning` does.

**An effect copies a status into a text field. How does a person read "Pågår" instead of `in_progress`?** Declare `shows_option_of = "desk_case.status"` on the text field, with a `when` if the field also holds free notes (3.3). The key stays what is stored and what the API returns; only the back office draws the label, from the translations of the select.

**How do I add a field to an installed module?** Add it to the file, raise `version`, and install the file again. Old records have no value for it.

**Where do I put a model that belongs to two apps?** Models are named after the module that owns them. Add the module that owns the model to `[module.dependencies]` (with the versions you tested) and `ref` to it.

**Can a module have no models?** The file parses with no `[[model]]`, but it adds nothing.

**Where are decisions recorded?** D11 (tiers), D45 (packages and the admin), D46 (backoffice and Customize), D47 (typed fields), D48 (governed fields), D49 (delete and search), D52 (translations, and a text field that shows an option's label), D56 (effects and assertions), D57 (computed fields, uniqueness, sequences), D58 (row-level access) in `docs/DECISIONS.md`; data classes in `docs/CONVENTIONS.md` section 5. D88 (model rules, Proposed) is built in its first slice (own fields, and the no-overlap amendment); D89 (delete rules on references, Proposed) is a design and nothing in it is built.

## 12. The bundled workflows

What the bundled modules do with sections 3.8 to 3.10 (each is exercised by a test in `crates/obop/tests/workflows/model_tests.rs`, or for the D95 rules of hr, fleet, documents, knowledge, sign and dashboards in `crates/obop/tests/workflows/people_collab_hints_tests.rs`):

| Module | Does |
|---|---|
| `sales` (built in) | `sale_order` has lines (`sale_order_line`); its `total_minor` is computed from them and `number` is `SO-00042`. `confirm` creates a draft `invoice` with a copy of every line (the caller needs `invoicing.user`). |
| `invoicing` (built in) | `invoice_line`; `total_minor` computed; `post` is refused for a total of zero, needs `invoicing.manager` and approval, and assigns `INV-2026-00042` from a gapless yearly series. |
| `product` (built in) | `sku` is unique. |
| `accounting` | An entry shows `total_debit` and `total_credit`; `post` is refused unless they are equal and assigns `JE/2026/00042` (gapless, yearly). Account and journal codes are unique. |
| `inventory` | `validate` (stock managers, approval) subtracts the quantity from the item at the source location and adds it to the item at the destination, creating missing items; one item per product, location and lot; moves are numbered `MV-00042`. Since 0.7.0 a move without a lot touches only the item without a lot, and a done move says in `done_on` the day the goods moved (the day of validation unless given before, never a day to come). |
| `purchase` | Orders are numbered `PO-00042`; the total is the sum of the line amounts; `receive` creates a draft stock move per line to the receiving location (the caller needs `inventory.user`). Since 0.5.0 a confirmed order and its lines are frozen (notes, expected day, receiving location and units arrived stay editable), a sent or confirmed order can be cancelled (confirmed: `purchase.manager`, an agent proposes), and `received_total` shows what the goods that arrived are worth. A receipt (`inventory_move` of kind receipt) with the order number as its `origin` counts towards the order: receiving books only the rest, and the units the warehouse books in are written back to the lines. |
| `pos` | Subtotals and the order total are computed; `pay` is refused until the payments cover the total and creates draft stock moves from the order's stock location; receipts are numbered gapless per year. A session's expected cash is its opening cash plus the cash of its paid sales, kept as it was at close; since 0.7.0 a cash sale refunded after its session closed is paid out of the session open at its till (`refund_session_id`, set by the server in `crates/modules/obop-finance/src/pos_cash.rs`), whose expected cash is that much lower, and with no session open there such a refund is refused (U8). |
| `expenses` | Claims are numbered `EXP-2026-0042`; an employee sees only their own, managers and finance see all. The person a claim is for (`employee`, compared trimmed and in lower case) cannot approve it unless the company setting `expenses_setting.allow_self_approval` is on (off by default; changed by an administrator, Expenses, Settings), and once a claim is submitted its `employee` no longer changes. Since 0.5.0 the submit action stamps `submitted_by` (readonly), and that person cannot approve the claim either (a name an agent stored, `ann/agent`, counts as the person behind the agent), so a claim written and submitted for a colleague needs a third person (U7). A person who approves an agent's plan to approve their own claim is refused before the plan is spent (`Dispatcher::before_approve`), so the plan stays for someone else. Since 0.6.0 a submitted claim is not changed, but for its receipt and payment details; `expenses_expense.withdraw` takes it back to a draft. |
| `hr` | Leave requests: employees see their own (`requested_by`), `hr.manager` sees all. `request` and `approve` are refused when the last day is before the first or no working days are given (keys `dates_in_order`, `days_given`); a new request is paid leave unless it says otherwise. Since hr 0.4.0 an employee may name their obop login (`hr_employee.user`, unique), and `requested_by` is filled from it when left out, on create and again when an update moves a request to another employee, so leave HR or an agent files for a linked employee is the employee's; requests filed before a login was set or changed keep their owner (docs/ISSUES.md R12). `hr_department.head_id` names the head as an employee. |
| `documents` | Confidential and restricted documents are visible to their owner and `documents.manager`; the rest to every reader (`open_to_all` is computed from `confidentiality`). |
| `knowledge` | `publish` stamps `published_on` with the day, once (a `set` effect, 3.10); the field is `readonly`. A new article is for the workspace and names its writer in `author_name`. |
| `fleet` | `send_to_workshop` and `back_in_service` move a vehicle to and from `maintenance`; a new service is dated today; its odometer reading is the one of the service, not copied from the vehicle, and the vehicle shows the higher of its own reading and those of its finished services (`odometer_now_km`, computed). |
| `sign` | `send` (from a template) stamps `sent_on` and the hand-marked `sign` stamps `signed_on`, each only when empty; a new template is `active`. |
| `timesheets` | Entries are private to their worker; `timesheets.manager` sees all. |
| `projects` | `progress` (percent of non-cancelled tasks that are done) and `estimate_minutes` are computed. |
| `helpdesk` | Tickets are numbered `TCK-00042`. |
| `dashboards` | A dashboard is visible to its owner, to `dashboards.manager` and, when `shared`, to every reader; its tiles follow it. A new tile counts records unless it says `sum`. |
