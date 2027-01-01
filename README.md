# obop · One business, one platform

[![CI](https://github.com/SpaceCorps/obop/actions/workflows/ci.yml/badge.svg)](https://github.com/SpaceCorps/obop/actions/workflows/ci.yml)
[![Licence AGPL-3.0-only](https://img.shields.io/badge/license-AGPL--3.0--only-blue)](LICENSE)
[![Latest release](https://img.shields.io/github/v/release/SpaceCorps/obop)](https://github.com/SpaceCorps/obop/releases)

**obop is an open-source business operating system for teams and AI agents.** It brings CRM, sales, invoicing, inventory and project work into one free, self-hostable ERP written in Rust. Use the same customer and product records across apps, whether you work in the browser, automate a task with the CLI or ask an AI assistant to do it.

[Explore the apps](https://obop.dev/apps/) · [Try it locally](#try-it-locally) · [Connect an AI agent](#ai-and-approvals) · [Read the docs](https://obop.dev/docs/) · [Build from source](#build-from-source)

![CRM board with leads grouped by stage, expected revenue and overdue closing dates](src/web/apps/site/public/pictures/apps/crm.png)

## From a lead to an invoice

A customer wants a quote for a batch of office furniture. Here’s how the order moves through obop.

1. **CRM** tracks the lead, its expected value and closing date.
2. **Sales** takes the customer from the lead when you create a quotation. Choose products and quantities, then confirm the order.
3. **Invoicing** shows a draft invoice that obop creates from the confirmed order’s line items. The invoice gets its number only when you post it.

[Walk through an €800 sale](https://obop.dev/apps/crm/#lead-to-invoice) or [see what happens when you reject an agent’s request to post the invoice](https://obop.dev/docs/agents/mcp/).

For example, an AI agent can ask the MCP server to post that €800 invoice. The `invoice__post` tool returns `approval_required` and a plan ID. If the reviewer rejects the request, the invoice stays in draft without an invoice number. [Connect an MCP client](https://obop.dev/docs/agents/mcp/) to try the approval flow.

## Apps for the rest of the business

Every instance includes Contacts, Products, CRM, Sales, Invoicing, HR and Equipment. Use Equipment for company assets such as laptops assigned to employees. Add Inventory for goods you stock and sell. Retail and other stock-based industry presets include it. Install more apps from **Customize → Modules → Marketplace** as you need them.

| Dashboards · Sales overview | Equipment · Company assets |
| --- | --- |
| ![Sales pipeline with totals and charts by stage](src/web/apps/site/public/pictures/apps/dashboards.png) | ![Company equipment register with assignments and status](src/web/apps/site/public/pictures/apps/equipment.png) |

| Inventory · Stock by location | Appointments · Weekly calendar |
| --- | --- |
| ![Inventory showing products, quantities on hand and reorder levels at each location](src/web/apps/site/public/pictures/apps/inventory.png) | ![Appointments calendar showing a week of studio bookings by person](src/web/apps/site/public/pictures/apps/appointments.png) |

| Area | What you can do | Apps |
| --- | --- | --- |
| Operations | Raise purchase orders, receive goods and track stock movements. | Purchase, Inventory, Manufacturing |
| Services | Schedule visits, assign tasks and record hours against projects. | Appointments, Field Service, Projects, Timesheets |
| Finance | Review expense claims and post balanced journal entries. | Expenses, Accounting |
| People | Manage time off, plan shifts and see who has each piece of equipment. | HR, Planning, Equipment |
| Customer support | Assign tickets and collect answers in a shared knowledge base. | Helpdesk, Knowledge |

## Status

**obop is pre-1.0.** App coverage varies. For example, Inventory updates quantities when you confirm a move, while Accounting still requires manual tax amounts. Check the [roadmap](https://obop.dev/roadmap/) and [localisation plans](docs/LOCALIZATION.md) before relying on a particular workflow or country requirement.

## AI and approvals

AI is optional. Ask **“Which leads are still open, and what are they worth together?”** Then ask the assistant to create a €4,800 lead for new café tables. At the **Assistant** level, every change waits for approval. Review the title, stage and amount before the lead exists. Only a person can approve the request.

![Assistant chat with the lead summary and a request awaiting approval](src/web/apps/site/public/blog/the-ai-agent-inside-obop/ai-panel-chat-and-proposal.png)

<details>
<summary>See the conversation and the approval request</summary>

| Ask the assistant | Review the proposed record |
| --- | --- |
| ![Assistant summarising open leads and proposing a new lead for Café Nordlicht](src/web/apps/site/public/pictures/assistant/chat.en.png) | ![Approval request showing expected revenue, stage and title with Reject and Approve and create buttons](src/web/apps/site/public/pictures/assistant/approval.en.png) |

</details>

- **In the back office**, [connect a model](https://obop.dev/docs/assistant/) and press <kbd>Ctrl</kbd> + <kbd>J</kbd> or <kbd>⌘</kbd> + <kbd>J</kbd>. Administrators choose one of four autonomy levels for the instance.
- **For an external agent**, use a [scoped token](https://obop.dev/docs/agents/tokens/) with [Model Context Protocol (MCP)](https://obop.dev/docs/agents/mcp/) over HTTP at `/mcp` or locally over standard input and output with `obop mcp`.

The web app, [CLI](https://obop.dev/docs/reference/cli/), [REST API](https://obop.dev/docs/reference/rest-api/) and MCP share one command catalogue. The server checks permissions and [approval rules](https://obop.dev/docs/agents/approvals/). It masks fields marked as personal data in records sent to agents. Prompts and free-text descriptions can still contain personal information.

## Try it locally

With Git and Docker Compose installed, start a local instance with PostgreSQL and sample data. The first build compiles the Rust server and the web apps.

```sh
git clone https://github.com/SpaceCorps/obop.git
cd obop
docker compose up --build -d
```

Once the server is ready, create your first administrator. Enter a password of at least 12 characters when prompted.

```sh
docker compose exec obop obop admin create alice --all-groups
```

Open [the back office](http://127.0.0.1:8080/admin/), sign in as `alice` and follow the two-factor setup if prompted. Open **CRM → Leads**, switch to **Kanban** and select **Open** to see the active pipeline.

Run `docker compose down` to stop the demo. Your database stays in the Compose volume. For deployment, backups and upgrades, read the [operator guide](docs/DEPLOY.md).

## Build from source

The Rust server delivers the React back office as static files. Development uses SQLite by default. You only need Node.js for the web build.

Install Rust via rustup and Vite+ (`vp`). The [Rust toolchain](src/rust-toolchain.toml), [Node.js version](src/.node-version) and [pnpm version](src/package.json) are pinned in [`src/`](src/). From the repository root, run these commands in a POSIX shell.

```sh
cd src
cargo run --locked -- modules check
vp install --frozen-lockfile
(cd web/apps/backoffice && vp build)
cargo run --locked -- admin create alice --all-groups
cargo run --locked -- serve --static web/apps/backoffice/dist
```

Sign in at [http://127.0.0.1:8080/](http://127.0.0.1:8080/). This build serves the back office at the root and stores local data in `src/obop.db`.

## Where to start

| Goal | Resources |
| --- | --- |
| Explore obop | [Website](https://obop.dev/) · [Getting started](https://obop.dev/docs/getting-started/) · [Product](docs/PRODUCT.md) · [Roadmap](docs/ROADMAP.md) |
| Write an app | [Module guide](docs/MODULES.md) · [Bundled packages](src/packages/) · [Native builds](docs/CUSTOMER-BUILDS.md) · [Example](src/examples/native-build/) |
| Work on the platform | [Architecture](docs/ARCHITECTURE.md) · [Rust crates](src/crates/) · [Web and mobile apps](src/web/apps/) · [Shared packages](src/web/packages/) · [UI guidelines](docs/UI-GUIDELINES.md) |
| Run an instance | [Deployment](docs/DEPLOY.md) · [Recovery](docs/RUNBOOK-RECOVERY.md) · [Observability](docs/OBSERVABILITY.md) · [Connectors](docs/CONNECTORS.md) |

<details>
<summary>Design decisions, specifications and research</summary>

- **Project** · [Decisions](docs/DECISIONS.md) · [Conventions](docs/CONVENTIONS.md) · [Engineering](docs/ENGINEERING.md) · [Business](docs/BUSINESS.md) · [Glossary](docs/GLOSSARY.md)
- **Business apps** · [Finance](docs/spec/finance.md) · [Sales and CRM](docs/spec/sales-crm.md) · [Supply chain](docs/spec/supply-chain.md) · [Retail and commerce](docs/spec/retail-commerce-marketing.md) · [People](docs/spec/people.md) · [Services](docs/spec/services.md)
- **Platform** · [Core](docs/spec/platform.md) · [AI](docs/spec/ai.md) · [CLI](docs/spec/cli.md) · [Integrations](docs/spec/integrations.md) · [Security and privacy](docs/spec/security-privacy.md)
- **Clients** · [User experience](docs/spec/ux.md) · [Branding](docs/spec/branding.md) · [Mobile](docs/spec/mobile.md) · [Mobile host](docs/spec/mobile-host.md) · [Mileage](docs/spec/rutsa.md)
- **Background** · [Working rules](CLAUDE.md) · [Handoff](docs/HANDOFF.md) · [Research](docs/research/README.md)

Specifications include proposals. The [decision register](docs/DECISIONS.md) takes precedence over earlier research.

</details>

## Licence and contributing

A small team at SpaceCorps and [community contributors](https://github.com/SpaceCorps/obop/graphs/contributors) build obop with help from AI agents. The project is self-funded.

obop is free to self-host under the [GNU Affero General Public License, version 3 only](LICENSE) (`AGPL-3.0-only`). There are no per-user fees or paid software editions. Odoo is a functional reference for this independent, clean-room implementation.

When distributing binaries, provide corresponding source as required by section 6. If people use your modified version over a network, prominently offer them the corresponding source for that version at no charge under section 13.

[Source code](https://github.com/SpaceCorps/obop) · [Attribution and third-party terms](NOTICE) · [Earlier Apache terms](https://github.com/SpaceCorps/obop/blob/061df2d8bd17b37bc5e610a1fbe3631fa1d3d0de/LICENSE-APACHE)

Earlier Apache grants remain in force. The code licence grants no right to brand a fork as an official SpaceCorps release. Contributions require DCO sign-off. The owner signs off commits and agents are credited with a `Co-Authored-By` trailer. There is no CLA. See [governance and open legal questions](docs/BUSINESS.md).
