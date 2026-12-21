---
title: "Writing an obop module manifest: models, fields and actions"
description: "How to write an obop module in one obop.toml file: the module table, models, fields with data classes and groups, and actions that need approval."
date: "2026-12-16"
author: "obop"
---

An obop module manifest is a single text file, `obop.toml`, that declares an app: its models, its fields and the actions that move a record from one state to the next. This post walks through the asset register from the module guide, shows what the install check demands, and says which parts of the format are still proposed. You do not need to write Rust; you need a text editor and the `obop` command.

## What is in an obop.toml file?

The [module guide](https://github.com/SpaceCorps/obop/blob/main/docs/MODULES.md) calls the file a module, or a package. It holds three kinds of thing: **models** (record types), **fields** (each with a kind, a data class, a description and a permission group) and **actions** (state transitions). Installing it registers the models with the one command dispatcher, so the same app is available at once over REST, MCP and the CLI. The [apps and modules page](/docs/concepts/apps-and-modules/) explains the split between an app, which people see in the launcher, and a module, which is how it is built.

The format is [TOML](https://toml.io/en/), which is easy to read and has no code in it. That is on purpose. The guide describes three tiers. Tier X1, the declarative one, is built: it has models, typed fields, data classes, groups, actions with assertions and effects, computed fields, unique fields, sequences and row-level access. Tier X2, richer expressions stored as data, is partly built. Tier X3, sandboxed WebAssembly components, is not built. Because an X1 package cannot run anything, an administrator can install one from an upload at runtime.

<figure style="margin:1.5rem 0">
<img src="/blog/writing-an-obop-module-manifest/diagram-manifest-to-commands.png" alt="Diagram, not a screenshot: an obop.toml file goes through the install check and produces commands, REST, MCP and CLI entry points, and screens." width="1100" height="420" loading="lazy" style="max-width:100%;height:auto">
<figcaption>A diagram of the path from manifest to commands and screens. It is not a screenshot.</figcaption>
</figure>

## How do you start the module table?

Every file begins with `[module]`. This is the start of the guide's tutorial module, `assets`:

```toml
[module]
id = "assets"
version = "0.1.0"
name = "Assets"
summary = "A register of company equipment with a holder and a life cycle from stock to retired."
license = "Apache-2.0"
maturity = "beta"
requires_core = "^0.2"

[module.dependencies]
base = "^0.2"
```

The `id` prefixes everything the module owns: a model must be called `assets` or `assets_<something>`, and by convention groups are named `assets.<role>`. The `version` is a [semantic version](https://semver.org/), and a later install of the same id must have a higher one. `requires_core` says which core versions the module runs on. Since decision D63 it is required for every package, as is a version range for every dependency in `[module.dependencies]`. The range syntax is the one [Cargo uses](https://doc.rust-lang.org/cargo/reference/specifying-dependencies.html), so `^0.2` means `>=0.2.0, <0.3.0`. The `license` is an [SPDX](https://spdx.org/licenses/) expression; it is required for the bundled catalogue and the marketplace, and optional for an upload.

## What does a model need?

A model needs a description and two groups. People who hold `read_group` can read records; people who hold `write_group` can create, update and delete them. The guide points out that the write group does not include the read group, so a manager needs both. Here is the category model of the tutorial:

```toml
[[model]]
name = "assets_category"
description = "A kind of asset, for example Laptops or Vehicles"
read_group = "assets.user"
write_group = "assets.manager"
```

From that alone obop generates nine commands per model: `get`, `list`, `search`, `create`, `bulk_create`, `update`, `delete`, `bulk_upsert` and `bulk_delete`. Two of them, the bulk upsert and the bulk delete, are marked PROPOSED in the guide. Use the others first. The limits are generous but real: a manifest is at most 256 KiB, with at most 50 models and 200 fields in total.

## What does every field have to declare?

Every field has a description and a data class, and the install check refuses a field without them. A field that is not personal or sensitive still has to say so, by writing `class = "none"`. A field that holds a person's name is `personal_data = true` and cannot be class `none`. The data class is what lets obop hide the field from an AI agent later; the post on [masking personal data from AI agents](/blog/masking-personal-data-from-ai-agents/) shows how.

The field kinds are `text`, `longtext`, `number`, `money`, `date`, `datetime`, `decimal`, `bool`, `select`, `ref`, `sequence`, `image` and `file`. There are no floats: money is a whole number of minor units such as cents. A `ref` points at another model, and the target must be in your package, or in a module you list under dependencies. Here are two fields from the tutorial's asset model:

```toml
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
```

The `group` on `purchase_price` hides the field from anyone who holds only `assets.user`: it is absent from reads and from the metadata. The [data model post](/blog/obop-data-model-one-shared-model/) covers refs and the other generated parts in more detail.

## How do actions and approvals work?

An action moves a `select` field, usually `state`, from one option to another. Once a field is the target of an action it is governed: `create` and `update` cannot set it freely, so the action is the only way to move it. The tutorial's last action is the interesting one:

```toml
  [[model.action]]
  name = "retire"
  description = "Write the asset off for good (manager only)"
  field = "state"
  from = "in_stock"
  to = "retired"
  group = "assets.manager"
  approval = true
```

With `approval = true`, a person who holds `assets.manager` runs it directly, but an AI agent can only propose it, and a person decides the proposal on the Approvals page. This is the same rule the bundled Invoicing app uses for posting. The post on [how agents propose and people approve](/blog/how-obop-agents-propose-and-people-approve/) follows one such request from start to finish, and the [approvals documentation](/docs/agents/approvals/) is the reference. An action can also carry assertions, which are conditions that must hold first, and effects, which change other records in the same transaction.

<figure style="margin:1.5rem 0">
<img src="/blog/writing-an-obop-module-manifest/docs-module-tutorial-section.png" alt="Screenshot of the Module manifest reference page of the obop documentation, captured from a local build of the website: the heading, the table of contents with the tutorial section and the first paragraph." width="1100" height="800" loading="lazy" style="max-width:100%;height:auto">
<figcaption>The manifest reference in the docs, captured from a local build. A real page, not a design preview.</figcaption>
</figure>

## How do sequences and numbered fields work?

A `sequence` field is a text field that the system numbers. It is read-only and unique, and its `format` needs exactly one `{seq}` or `{seq:N}` token, with optional `{year}` and `{month}`. `assign_on` names the action that hands out the number; without it, the number is given when the record is created. `gapless = true` forbids deleting a record that holds a number, and `reset` can be `never`, `year` or `month`. The counter is kept in a record per model, field and period, and it is committed in the same transaction as the record, so a failed action uses no number. The Helpdesk package uses `TCK-{seq:05}`; the built-in Invoicing app uses `INV-{year}-{seq:05}` with a yearly reset, which a later post in this series covers.

## What happens when you ship version 0.2.0?

A manifest is not written once. The guide says that a later install of the same id must have a higher version, and that an update is one atomic batch. Additive changes, such as a new model, an optional field, a select option or an action, need nothing: records keep their data and the new parts start empty. Breaking changes are refused with a readable message unless the new version declares a `[[migration]]` step for them. The steps are declarative and limited: rename a field, set a default, drop a field with confirmation, or reformat a decimal or datetime field. A removed field, a retyped field or a removed select option is breaking, and so is a new required field while records exist.

The plan shown before an update lists the release notes from `changelog`, what changes in the models and which installed modules depend on this one. The last update can be rolled back, one level deep, unless it deleted or rewrote data. Uninstalling a module removes its commands and screens but keeps the records, and installing it again brings them back. Rollback and upgrade are actions an agent may only propose.

## How do you test a manifest before you install it?

Start with the commands that need no database. `obop modules check` parses each file, runs the install gate and applies the rules that need no database, such as built-in ids and satisfiable dependency ranges. It prints `ok`, `warn` or `FAIL` per file and exits non-zero when a file fails.

```bash
obop modules check docs/modules/assets.toml
obop modules describe docs/modules/assets.toml
obop modules install docs/modules/assets.toml --db sqlite:///tmp/x.db
```

`obop modules describe` prints what the package declares: models, groups, actions, field kinds and classes. Add `--json` for a stable shape. The install command runs exactly the checks of an upload and then registers the models. If you would rather not write the file by hand, the Customize app has a Module builder form that writes the `obop.toml` for you. The guide also notes that a real end-to-end test installs the tutorial module and triggers every documented error, so the example file in [docs/modules/assets.toml](https://github.com/SpaceCorps/obop/blob/main/docs/modules/assets.toml) is not a sketch.

<figure style="margin:1.5rem 0">
<img src="/blog/writing-an-obop-module-manifest/docs-helpdesk-app-page.png" alt="Screenshot of the Helpdesk app page on the obop website, captured from a local build: the app name, its maturity, version and licence, and a short description." width="1100" height="800" loading="lazy" style="max-width:100%;height:auto">
<figcaption>The Helpdesk app page, generated from the metadata in <code>packages/helpdesk.toml</code>. A real page captured locally.</figcaption>
</figure>

## Which real manifests can you copy from?

The repository ships bundled packages as plain files. [packages/helpdesk.toml](https://github.com/SpaceCorps/obop/blob/main/src/packages/helpdesk.toml) uses a `sequence` field, `TCK-{seq:05}`, for ticket numbers and has an open-to-closed flow of actions. [packages/projects.toml](https://github.com/SpaceCorps/obop/blob/main/src/packages/projects.toml) shows a larger package with several models. The code that parses and checks all of this lives in [manifest.rs](https://github.com/SpaceCorps/obop/blob/main/src/crates/kernel/obop-pkg-manifest/src/manifest.rs) and [installer.rs](https://github.com/SpaceCorps/obop/blob/main/src/crates/kernel/obop-pkg/src/installer.rs). Dates in a package are `YYYY-MM-DD`, and instants follow [RFC 3339](https://www.rfc-editor.org/rfc/rfc3339).

For a short video on the format itself, see [INI vs JSON vs TOML vs YAML: Which Config Format Wins?](https://www.youtube.com/watch?v=W3AdDqkJykY) from the Real Python channel. It is about configuration formats in general, not about obop.

## What can a manifest not do yet?

Be honest about the limits before you plan around them. The guide lists them. A declarative package runs no code, so it cannot send email, call a payment provider or run on a schedule. Computed fields are small on purpose: sums, counts, minimums and maximums over child records, and no date arithmetic. A state field is protected, but a posted record can still be edited in its other fields unless the module adds a guard. `delete` is plain: no cascade and no soft delete. Search is evaluated in memory, so a very large table is slow. Package signing is not built. The [roadmap](/roadmap/) tracks what is planned, and the guide marks proposed items with D-numbers from [docs/DECISIONS.md](https://github.com/SpaceCorps/obop/blob/main/docs/DECISIONS.md).

## What to read next

Read the full [module manifest reference](/docs/reference/module-manifest/), then try the tutorial with a throwaway SQLite database. The next post, [modules and the free marketplace](/blog/modules-and-marketplace/), explains how a finished package gets installed and updated. For the permission side, read [permission groups](/docs/concepts/permission-groups/) and [the CLI reference](/docs/reference/cli/). The source is on [GitHub](https://github.com/SpaceCorps/obop).
