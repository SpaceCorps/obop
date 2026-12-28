---
name: obop
description: Work with an obop instance (the open-source business platform in Rust) as an AI agent. Read and draft CRM, sales, invoicing, stock and other business records over MCP, REST or the obop CLI with a scoped agent token, and hand the steps that need approval to a person.
---

# obop

obop is an open-source (AGPL-3.0-only) business platform: CRM, sales, invoicing, stock, purchasing, HR, projects, helpdesk and a web shop on one shared data model. It is below version 1.0. SpaceCorps does not offer hosted obop instances yet, so you always work with an instance that someone runs themselves (Docker with PostgreSQL, or locally on SQLite).

## When to use this skill

- The user runs an obop instance and wants an agent to read, search or draft business records there.
- The user asks how to connect an MCP client, a script or a shell to obop.
- The user wants to know what obop is, what is built and what is not.

Do not use obop for payment processing or payroll filing.

## Before you start

You need two things from the user:

1. **The instance address**, for example `https://erp.example.com` or `http://127.0.0.1:8080`. There is no public instance to fall back on.
2. **An agent token** with only the permission groups the task needs. A person creates it in the back office, over REST (`POST /api/auth/agent-token`) or with `obop agent-token NAME --scopes base.user,crm.user`. A token can only narrow what its owner may do. Never ask the user for their password.

## How to connect

- **MCP over HTTP:** the instance serves Streamable HTTP at `https://YOUR-INSTANCE/mcp`. Send `Authorization: Bearer <agent token>`.
- **MCP over stdio:** `obop mcp --db <database url> --token <agent token>`.
- **REST:** `POST /api/<model>/<command>` with `list`, `search`, `get`, `create`, `update`, `delete` and each model's actions. The instance describes its API at `/api/openapi.json`.
- **CLI:** `obop call <model> <command> ...`, for shells and cron jobs.

Call `GET /api/meta` (or MCP `tools/list`) first. It lists exactly the models, fields and actions your token may use.

## Rules the server enforces

- **Masking:** personal data comes back as placeholders such as `EMAIL_1`. Pass them back unchanged; the server restores them. Financial, HR, special-category and secret fields are withheld from agents.
- **Approvals:** deletes and the actions a module marks (for example posting an invoice) return HTTP 202 `approval_required` with a plan id and change nothing. Stop, tell the user what you proposed, and let a person approve it in the back office.
- **Busy database:** a 503 with `Retry-After` carries `applied`. `none` means repeat the call. `unknown` means read before you repeat a write. `partial` means read the records it touched before you do anything else.

## Where to read more

- Agent guide: https://obop.dev/docs/agents.md
- MCP set-up per client: https://obop.dev/docs/agents/mcp.md
- REST API: https://obop.dev/docs/agents/rest.md
- Approvals: https://obop.dev/docs/agents/approvals.md
- Self-hosting: https://obop.dev/docs/reference/self-hosting.md
- Every page in one file: https://obop.dev/llms-full.txt
- Source: https://github.com/SpaceCorps/obop
