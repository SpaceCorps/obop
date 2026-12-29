---
title: "obop modules and the free marketplace: install, pin and publish"
description: "How obop installs modules from a free marketplace: the bundled catalog, version ranges, the install plan, updates, and how to publish your own static catalog."
date: "2026-12-16"
author: "obop"
---

The obop marketplace is a free catalog of modules that an administrator installs into a running instance. This post explains what is bundled, how installation and version pinning work, how to publish a marketplace of your own, and what the project has decided but not yet built. It is based on the repository's module guide and the [marketplace page](/marketplace/), and where the two differ the code wins.

## What is a module, and what is bundled?

A module is the way an app is built; the [apps and modules page](/docs/concepts/apps-and-modules/) puts it as "an app is what people see, a module is how it is built". There are three kinds. Built-in apps (Contacts, Products, CRM, Sales, Invoicing, Connectors and the server side of Mileage) are written in Rust, always present and cannot be removed. Bundled packages are plain files in the [packages directory](https://github.com/SpaceCorps/obop/tree/main/src/packages) that are compiled into the program and installed on demand. Your own modules are anything you write and upload, or publish through a marketplace of your own.

A package is one `obop.toml`-format text file with no code, which is why an administrator can install it at runtime. The post on [writing a module manifest](/blog/writing-an-obop-module-manifest/) shows the format. The marketplace page says there are 24 bundled packages while the directory holds more files than that, so treat any count as approximate and read the [catalog on the site](/marketplace/), which lists name, id, version and description for each.

<figure style="margin:1.5rem 0">
<img src="/blog/modules-and-marketplace/docs-marketplace-page.png" alt="Screenshot of the Marketplace page on the obop website, captured from a local build: the heading, the bundled catalog paragraph and the first rows of the package table with Project and Helpdesk." width="1100" height="800" loading="lazy" style="max-width:100%;height:auto">
<figcaption>The marketplace page, captured from a local build of the site. A real page, not a design preview.</figcaption>
</figure>

## How do you install a package?

In the web app, an administrator opens Customize, then Modules, then the Marketplace tab, chooses an app and presses Install. Installing needs the administrator group. From the command line it is three commands:

```bash
obop modules market                       # list what is available
obop modules install-from helpdesk        # install one
obop modules list                         # see what is installed
```

These are in the [CLI reference](/docs/reference/cli/). You can also install a file directly with `obop modules install FILE`, or upload one in the Marketplace tab, which checks the file and shows what installing it would do before anything happens. Uninstalling removes the commands and screens but keeps the data in the database, and installing the module again brings the records back.

## What does the install plan do?

Every install and upgrade first computes a plan before it changes anything. The [module guide](https://github.com/SpaceCorps/obop/blob/main/docs/MODULES.md) says the plan checks whether the core version is right, whether every dependency is present at a version that satisfies its requirement, and in what order modules must be installed. A dependency that is not installed but is in the marketplace is installed first, in dependency order. A cycle, a missing dependency, a core mismatch or a conflict is a blocker: the plan lists it and nothing is installed.

Then the install runs as one operation: validate, run the gate, check collisions, register, store. If a step fails, the earlier steps are undone. The `obop modules plan FILE|ID` command prints the plan without installing. An AI agent may call the read-only plan, but it can only propose the install itself, and one human approval runs the whole plan once. This is the same propose-and-approve pattern described in [how agents propose and people approve](/blog/how-obop-agents-propose-and-people-approve/).

<figure style="margin:1.5rem 0">
<img src="/blog/modules-and-marketplace/diagram-marketplace-host-to-install.png" alt="Diagram, not a screenshot: a static host serving index.json and package files is added to an instance with OBOP_MARKETPLACE_URL, then a plan, the install gate and one atomic install run." width="1100" height="420" loading="lazy" style="max-width:100%;height:auto">
<figcaption>A diagram of the path from a marketplace host to an installed package. It is not a screenshot.</figcaption>
</figure>

## How does version pinning work?

Each module declares `requires_core`, the core versions it runs on, and a range for every module it depends on. The syntax is the one used by [Cargo](https://doc.rust-lang.org/cargo/reference/specifying-dependencies.html), implemented in a small file, [semver.rs](https://github.com/SpaceCorps/obop/blob/main/src/crates/kernel/obop-pkg-manifest/src/semver.rs), on top of [semantic versioning](https://semver.org/). Below 1.0 a minor bump is the breaking part, so `^0.2` means `>=0.2.0, <0.3.0`. For a package from the marketplace, `requires_core` and every dependency range must have an upper bound, so `*` and `>=0.2` are refused there.

The range is enforced both ways. An update is blocked when an installed module supports a range of this one that the new version leaves. Updates are never automatic: an administrator updates a package under Customize, Modules, Updates, or with `obop modules update ID`. The plan then shows the release notes, what changes in the data and which installed modules depend on it. An update is one atomic batch, and a package can carry `[[migration]]` steps. `obop modules rollback ID` puts back the version before the last update, one level deep, unless the update deleted or rewrote data.

## What is the licence rule?

Every package in the bundled catalog or the marketplace must declare a `license`, an [SPDX](https://spdx.org/licenses/) expression such as `Apache-2.0` or `MIT OR Apache-2.0`. The project itself uses AGPL-3.0-only under the 2026-12-28 owner update in [docs/DECISIONS.md](https://github.com/SpaceCorps/obop/blob/main/docs/DECISIONS.md). Ruling OR-17 in the same file says the free registry lists only plugins with an [OSI-approved](https://opensource.org/licenses) licence, and that a closed plugin can be sideloaded but not listed. I did not find that check in the install code. What the code and guide do say is that `proprietary` and `UNLICENSED` are allowed and flagged on the card. So treat OR-17 as the stated policy for the project's own registry, not as something your instance enforces for a third-party host. There are no paid listings and none are planned.

## How do you publish your own marketplace?

A marketplace is any HTTP or HTTPS host that serves two things:

```text
index.json                 a list of the packages
packages/<id>.toml         the obop.toml of each package listed
```

`index.json` is an array of objects with `id`, `name`, `version`, `description` and an optional `author`. The guide adds optional catalog keys such as `summary`, `license`, `requires_core`, `maturity`, `categories`, `keywords` and `dependencies`, so the Modules page can show cards and badges without fetching every manifest. An entry that does not parse is left out rather than failing the whole catalog. Package ids may contain only lowercase letters, digits and `_`.

Point an instance at the host with the environment variable `OBOP_MARKETPLACE_URL=https://example.com/market`, listed in the [environment reference](/docs/reference/environment/). The instance shows the bundled catalog first and your host after it; if the same id exists in both, the bundled one wins. Every download is validated like an upload, and responses are limited to 1 MiB. The loading code is [marketplace.rs](https://github.com/SpaceCorps/obop/blob/main/src/crates/kernel/obop-pkg-catalog/src/marketplace.rs). Before you publish, run `obop modules check --catalog FILE`, which also demands what the marketplace demands.

<figure style="margin:1.5rem 0">
<img src="/blog/modules-and-marketplace/apps-directory-page.png" alt="Screenshot of the Apps page on the obop website, captured from a local build: the directory of built-in and installable apps that each have an app page." width="1100" height="800" loading="lazy" style="max-width:100%;height:auto">
<figcaption>The apps directory, captured from a local build of the site. A real page, not a design preview.</figcaption>
</figure>

## What are the limits today?

The [marketplace page](/marketplace/) is plain about them. Package signing is not built, and there are no ratings. Updates are manual. A package cannot run code or reach the network, which limits what a bad one can do, but it can still declare misleading fields or permissions, so read the `obop.toml` before you install a package from a host you do not run. The code tiers that would let packages call other systems are planned, not built, and the [roadmap](/roadmap/) says so too. Treat a third-party marketplace like any other software source.

For background on package managers and version ranges in general, the short video [What Is Semantic Versioning?](https://www.youtube.com/watch?v=6hz4edk5uh0) from Web Dev Simplified covers the numbering that the ranges above rely on. It is not about obop.

## What to read next

Read the [module manifest reference](/docs/reference/module-manifest/) for every key, the [security reference](/docs/reference/security/) for the install gate that refuses fields without a data class, and the [self-hosting guide](/docs/reference/self-hosting/) if you run your own instance. The post on [self-hosting with Docker and PostgreSQL](/blog/self-hosting-obop-docker-postgresql/) covers running an instance. The source is on [GitHub](https://github.com/SpaceCorps/obop).
