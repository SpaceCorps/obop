---
title: "Platform"
description: "How the obop platform works: instances with one database per business, modules and the marketplace, permission groups, data classes and masking, approvals, and the MCP, REST and CLI surfaces."
lead: "One program, one data model, four ways in. This page explains how the pieces fit."
eyebrow: "How it works"
---

## One instance per business

Each business runs in its own **instance** with its own database, its own users and its own address. You run the program yourself: one `obop serve` is one instance. The same program has a second mode, a control plane (`obop platform serve`), where people sign up and create their own instances; the person who creates an instance is its first administrator. SpaceCorps runs one for a free trial (choose Try it free at the top of the page); paid hosting is not offered yet. See [Instances](/docs/concepts/instances/).

Storage is SQLite for trying things out and PostgreSQL for real use. Records are stored as JSON documents for now; the command layer checks field types, and a schema manager is planned.

## Modules are apps

An app is a **module**: a description of models, fields, permission groups and workflow actions. Six built-in apps have a page on this site (Contacts, Products, CRM, Sales, Invoicing, Connectors). 24 more are bundled as packages, 22 of them with a page too. You add apps from the marketplace in a click, or upload your own file.

Because every module goes through one registry, a contact is the same contact in CRM, Sales and Invoicing, and every module gets the same API, screens, permissions and privacy rules. See [Apps and modules](/docs/concepts/apps-and-modules/) and the [list of apps](/apps/).

## Marketplace

The marketplace is a static host serving `index.json` and one `obop.toml` per package. The bundled catalog ships inside the program; you can point an instance at your own host too. Every download is validated like an upload. See [Marketplace](/marketplace/).

## Permissions

Permission groups such as `crm.user` or `invoicing.manager` are named by models, fields and actions. People hold groups; agent tokens hold a subset of their owner's groups. See [Permission groups](/docs/concepts/permission-groups/).

## Data classes and masking

Every field declares a data class (none, public directory, internal, confidential HR, special category, financial, secret) and whether it is personal data. People see values under their permissions, except fields of class secret, which are never returned. Agents see personal data as placeholder tokens and sensitive classes not at all, and can pass tokens back to refer to a value without seeing it. See [Data classes and masking](/docs/concepts/data-classes-and-masking/).

## Workflows and approvals

State changes are named actions. An action can need a stricter group and can need approval. An agent can only propose an action that needs approval: the server returns a plan and changes nothing until a person approves it. Deleting records is also proposed by agents. See [Workflows and approvals](/docs/concepts/workflows-and-approvals/).

## Four ways in, one set of commands

| Surface | For                       | How                                                                                                    |
| ------- | ------------------------- | ------------------------------------------------------------------------------------------------------ |
| Web app | People                    | Generated from the module descriptions: lists, boards, forms.                                          |
| REST    | Scripts, services, agents | `POST /api/{model}/{command}` with a bearer token. [REST reference](/docs/reference/rest-api/)         |
| MCP     | AI agents                 | `obop mcp` over stdio or `/mcp` over HTTP, one tool per command. [Connect over MCP](/docs/agents/mcp/) |
| CLI     | Shells and cron           | `obop call model command key=value`. [CLI reference](/docs/reference/cli/)                             |

All of them call the same dispatcher, so permission checks, masking and approvals are identical.

## Before you deploy

Check the permissions, storage and operator settings for your installation.

- Packages can request a WebAssembly check of an integer or send selected fields to a remote app by signed HTTPS webhook. Each command needs explicit operator approval for that package version. A component needs an isolated host.
- CRM, Sales and Invoicing limit records by owner and manager role. Order and invoice lines follow their parent. Shared directories and accounting books remain visible to their respective roles. Assign existing records when upgrading.
- On a tracked record, open Change history to see who changed what and when. You need current read access to the record and each field. History saves and shows old and new values only for stored, non-personal choice, yes/no and integer fields with class `none`. Other changes show only the field name. Agents never see values in history. Ordinary reads are excluded. The security log covers account and security events separately.
- A business owner with `api.export_owner` can export records and files after signing in again. Protect the downloaded archive. A list still exports up to 20,000 rows as CSV. Use sealed backups for recovery. `obop backup --plain` can include the generated secret key when `OBOP_SECRET_KEY` is unset.
- The control plane schedules daily backups when the operator sets `OBOP_INSTANCE_BACKUP_DIR`. Provide persistent storage, keep the keys separately and test a restore.

The [roadmap](/roadmap/) lists what is built and what is not.
