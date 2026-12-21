---
title: "The obop data model: one shared model for every app"
description: "In obop every app is a module file of models and fields, each with a data class and a permission group. How refs link apps and what is generated from the file."
date: "2026-12-15"
author: "obop"
---

The obop data model is the part of the platform that every other feature rests on. Contacts, CRM, Sales and Invoicing do not keep private copies of a customer; they declare models and fields in one shared registry, and refs link them. This post explains how a model, a field and a ref are declared, what obop generates from that declaration, and which parts are still only proposed.

## What is a model in obop?

A model is a kind of record, such as a lead, an invoice or a ticket. The [apps and modules page](/docs/concepts/apps-and-modules/) puts it simply: an app is what people see in the launcher, a module is how it is built. A module is described by models, a model has fields, and a model can have actions that move a record from one state to another.

The module file is TOML, a plain text format described at [toml.io](https://toml.io/en/), usually called `obop.toml` or, for a bundled package, `<id>.toml` in the [packages directory](https://github.com/SpaceCorps/obop/tree/main/src/packages). A package contains no code, so an administrator can install it at runtime. The [module guide](https://github.com/SpaceCorps/obop/blob/main/docs/MODULES.md) and the [manifest reference](/docs/reference/module-manifest/) are the two documents to keep open.

## What does a field declare?

Every field has a kind, a description, a data class and a permission group. The kinds in the reference are `text`, `longtext`, `number`, `money`, `date`, `datetime`, `decimal`, `bool`, `select`, `ref`, `sequence`, `image` and `file`. Fields default to `text`. Here is a field from the guide's example, an asset's purchase price:

```toml
[[model.field]]
name = "purchase_price"
description = "Price paid (minor currency units, e.g. cents)"
class = "none"
kind = "money"
group = "assets.manager"
```

Two rules are worth noting. First, the description and the class are not optional: the install check refuses a field without them, and `class = "none"` has to be written out to say that a field is neither personal nor sensitive. Second, `group` decides who sees the field. A person who holds only `assets.user` does not see `purchase_price` at all; it is absent from `/api/meta` and from reads. The default group of a field is the model's `read_group`. The [permission groups page](/docs/concepts/permission-groups/) explains the model-level groups.

<figure style="margin:1.5rem 0">
<img src="/blog/obop-data-model-one-shared-model/docs-module-manifest-page.png" alt="Screenshot of the Module manifest reference page of the obop documentation, captured from a local build of the website: the heading and the first tables describing the keys of a module file." width="1100" height="800" loading="lazy" style="max-width:100%;height:auto">
<figcaption>The module manifest reference in the docs, captured from a local build. A real page, not a design preview.</figcaption>
</figure>

## Why does every field carry a data class?

Because masking and permissions need to know what a value is. The seven classes (`none`, `public_directory`, `internal`, `confidential_hr`, `special_category`, `financial` and `secret`) are defined in the [obop-types crate](https://github.com/SpaceCorps/obop/tree/main/src/crates/kernel/obop-types), and a field can also be marked `personal_data = true`. A personal-data field may never be class `none`. The class then drives what an AI agent sees, as the post on [masking personal data from AI agents](/blog/masking-personal-data-from-ai-agents/) shows: tokens for personal data, nothing for the sensitive classes.

Making this a rule of the declaration, not a habit of each developer, is the design choice. A field with no class cannot be installed, so there is no unclassified field for an agent to read by accident. The [conventions document](https://github.com/SpaceCorps/obop/blob/main/docs/CONVENTIONS.md) fixes the spelling of the class names and permission groups across the repository.

## How do apps share one model?

By refs. A field of kind `ref` names the model it points to with `to`. The guide's example has three kinds of ref: `category_id` points at a model of the same package, `supplier_id` points at `party`, the Contacts model that belongs to the built-in `base` module, and `replaces_id` points at its own model. The package lists `base` in its dependencies, and the installer also checks at install time that `party` is registered. Dependencies name the versions each side accepts, and a dependency that might be absent is not offered, because a ref to a missing model could not work.

This is what makes the model shared. A helpdesk ticket can point at a contact, a quotation and an invoice can point at the same contact, and a change to that contact is one change. For a real file, read [helpdesk.toml](https://github.com/SpaceCorps/obop/blob/main/src/packages/helpdesk.toml), which declares an SLA model and a ticket model with their groups, or [projects.toml](https://github.com/SpaceCorps/obop/blob/main/src/packages/projects.toml). The relational idea behind refs is the one databases call a [foreign key](https://en.wikipedia.org/wiki/Foreign_key), and the PostgreSQL manual describes [constraints](https://www.postgresql.org/docs/current/ddl-constraints.html) in general terms. One limit: what happens to a record when the record it points at is deleted (`on_delete`) is marked in the manifest reference as proposed and not built. Today the default is `refuse`.

<figure style="margin:1.5rem 0">
<img src="/blog/obop-data-model-one-shared-model/diagram-module-file-to-surfaces.png" alt="Diagram, not a screenshot: a module file with a model, fields and actions is checked by the registry at install and produces nine commands per model, one command per action, REST endpoints, MCP tools, CLI commands and list, board and form screens." width="1100" height="420" loading="lazy" style="max-width:100%;height:auto">
<figcaption>A diagram of what is generated from one module file. It is not a screenshot.</figcaption>
</figure>

## What does obop generate from a model?

From the declaration obop generates nine commands for every model: `get`, `list`, `search`, `create`, `bulk_create`, `update`, `delete`, `bulk_upsert` and `bulk_delete`. For a model named `lead` that gives `lead.get`, `lead.list` and so on. Each action adds one more command, such as `lead.qualify`. The same commands appear as REST endpoints, as MCP tools and as CLI commands, and the back office draws list, board and form screens from the same description.

Permissions, masking and approvals come for free, because they live in the dispatcher and not in each app. That is the same single path the post on [one command through three doors](/blog/one-command-three-doors-cli-rest-mcp/) follows, and the [REST API reference](/docs/reference/rest-api/) shows the `POST /api/{model}/{command}` shape. An action that sets `approval = true` turns into a plan that a person must approve, which the post on [agents proposing and people approving](/blog/how-obop-agents-propose-and-people-approve/) walks through.

## What else can a field be?

The reference describes a few kinds that carry more logic. A `sequence` field is a text field numbered by the system: it is read-only and unique, and its `format` is something like `INV-{year}-{seq:05}`. With `gapless = true` a numbered record cannot be deleted, and the counter is committed in the same transaction as the record, so a failed action uses no number. A `select` field lists its options. A package can also declare computed totals in a small built-in expression language. Further code tiers, CEL expressions and WebAssembly components, are planned but not built, so a package runs no code of its own.

## What are the honest limits?

Three limits come straight from the docs.

- **Row rules are per app.** Groups decide which models, fields and actions a person may use. Which records they see can be narrowed by row rules, which an app declares per model. A model with no row rule shows every record to everyone who can read it, and CRM, Sales and Invoicing declare none.
- **Uninstalling keeps the data.** Removing a package removes its commands and screens, but the records stay in the database and return if you install the package again.
- **The marketplace is early.** Bundled packages install from a catalogue, and an upload or your own marketplace also works; see the [marketplace page](/marketplace/). The [roadmap](/roadmap/) says what is not built.

The architecture notes in [docs/ARCHITECTURE.md](https://github.com/SpaceCorps/obop/blob/main/docs/ARCHITECTURE.md) explain how the kernel crates fit around this registry, and the [README](https://github.com/SpaceCorps/obop/blob/main/README.md) gives the project's own summary. A third-party video on the general idea of primary and foreign keys is [What is a Foreign Key Constraint? Understanding Primary & Foreign Keys](https://www.youtube.com/watch?v=5kiMg7GXAsY) from CockroachDB. It is about relational databases in general, not about obop.

<figure style="margin:1.5rem 0">
<img src="/blog/obop-data-model-one-shared-model/docs-apps-and-modules-page.png" alt="Screenshot of the Apps and modules page of the obop documentation, captured from a local build of the website: the heading, what a module declares and the list of generated commands." width="1100" height="800" loading="lazy" style="max-width:100%;height:auto">
<figcaption>The apps and modules page in the docs, captured locally. A real page, not a design preview.</figcaption>
</figure>

## What to read next

Read [apps and modules](/docs/concepts/apps-and-modules/), then [the module manifest reference](/docs/reference/module-manifest/) and try `obop modules describe`, which prints what a package declares without a database. For what an agent is then allowed to do with those fields, read [the agent tokens post](/blog/obop-agent-tokens-scopes-and-revocation/). The first example to read is [Contacts and Invoicing on the apps page](/apps/), and the code is in the [obop repository](https://github.com/SpaceCorps/obop).
