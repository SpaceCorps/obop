---
title: "FAQ"
description: "Frequently asked questions about obop: status, licence, pricing, data, agents and MCP, apps, hosting, languages and how it compares."
---

## General

### What is obop?

An open-source business platform with CRM, sales, invoicing, products, contacts and connectors built in, 24 more apps bundled as packages in a marketplace (22 of them have a page on this site), and a REST API, MCP server and command line generated from the same definitions. See [Platform](/platform/).

### Is it ready for production?

Not yet. obop is below version 1.0, so a release can still change things. The built-in apps are marked Stable, the other apps Beta or Experimental. Read the [roadmap](/roadmap/) and the limits on [Security and privacy](/docs/reference/security/) before you rely on it.

### What does it cost?

obop is free to use and to self-host. Dedicated hosting on a server of its own is planned from €29 a month, plus €15 for each extra 50 GB of storage; it is not offered or charged yet. A free trial instance on a SpaceCorps server is available now (choose Try it free at the top of the page); it needs no card. See [Pricing](/pricing/).

### Which licence?

The code is on GitHub under the AGPL-3.0-only licence for the whole project: free to use, change and self-host, with no paid edition. The full text is in the [LICENSE](https://github.com/SpaceCorps/obop/blob/main/LICENSE) file.

### What is it written in?

Rust for the backend and Vite+ with React for the web apps. This website is built with VitePress.

## Using obop

### How do I add an app?

Open _Customize_, then _Modules_, then the _Marketplace_ tab, and install one. From the command line: `obop modules install-from helpdesk`. You can also upload your own `obop.toml`. See [Apps and modules](/docs/concepts/apps-and-modules/).

### Can I write my own app?

Yes, as one text file. A package can declare computed totals, numbered fields and actions that change other records. An operator can approve a specific command to run an integer check in an isolated WebAssembly component or send selected fields to a remote app in a signed HTTPS request. See the [module manifest reference](/docs/reference/module-manifest/).

### Can my app calculate totals?

Yes, simple ones. A field can be computed from the record's own fields and its lines, for example `sum(lines.amount)` or `quantity * unit_price`, and cannot then be edited. Packages are declarative on purpose, so administrators can install them safely: the expression language is deliberately small and cannot call anything. CEL expressions and WebAssembly extensions are planned.

### What happens to my data if I uninstall an app?

The commands and screens go away and the data stays in the database. Installing the app again brings the records back.

### Can I change an installed app?

Raise its `version` and install the file again. Adding optional fields needs nothing more. To rename or drop a field, or to fill a value into existing records, declare a `[[migration]]` step in the new version; see [Apps and modules](/docs/concepts/apps-and-modules/).

## Agents

### Can an agent see my customers' emails?

Not in clear. It sees placeholder tokens such as `EMAIL_1`. See [Masking tokens](/docs/agents/masking/).

### Can an agent post an invoice or delete a record?

It can propose either; a person approves. See [The approval loop](/docs/agents/approvals/).

### Does obop work with Claude, ChatGPT, Cursor or other tools?

obop has an MCP server over stdio, an MCP endpoint at `/mcp` on every instance (Streamable HTTP, with an agent token or a browser sign-in) and a REST API; see [Connect over MCP](/docs/agents/mcp/). The remote endpoint is covered by our own automated tests (Rust over HTTP and Playwright); no run with a real MCP client is recorded. The browser sign-in for Claude Desktop, claude.ai and Claude Code has not been tried with those apps yet.

### How do I stop an agent?

Revoke its token. The owner of the token opens _Customize, Security, Agent tokens_ and chooses **Revoke**. Tokens made with `obop agent-token` or over REST are in the same list. The REST API and `/mcp` refuse a revoked token at once. A running `obop mcp` command checked its token only when it started, so stop that command too.

You can revoke only your own tokens. An administrator cannot revoke a single token of another person, but can disable or offboard the account, which stops all of its tokens. An app that connected through the browser sign-in is listed under _Customize, Security, Connected apps_, where its owner can revoke it at once. See [Safety](/docs/agents/safety/).

## Hosting and data

### Where is my data?

Where you run obop: each instance keeps its records in its own database (SQLite or PostgreSQL). A trial instance on a SpaceCorps server is deleted, with its data, when the trial ends; paid hosting is not offered yet.

### How do I back up?

Run `obop backup --db URL --out DIR`: a consistent copy taken while the server runs, sealed (encrypted) when a key is set, which `obop restore` reads back; see the [CLI reference](/docs/reference/cli/) and [Self-hosting and operations](/docs/reference/self-hosting/). `OBOP_BACKUP_SCHEDULE` together with `OBOP_BACKUP_DIR` makes `obop serve` take backups on a timer. Point-in-time recovery is not run by obop; your database server needs its own for that. The control plane schedules daily instance backups when the operator sets `OBOP_INSTANCE_BACKUP_DIR` and provides persistent storage.

### Can I export everything?

With a recent personal sign-in and the direct `api.export_owner` grant, use **Export business** under Customize → Security or `obop business export --output business.tar --wait`. The downloaded TAR includes business records and uploaded files across roles. Keep it private. It is unencrypted and excludes account credentials. A list exports as CSV up to 20,000 rows. Use sealed backups for recovery.

### Which languages is the website in?

The home page, the app pages (the translated app pages keep each app's description, some cards and most of the developer details in English), pricing, About, Platform and a few documentation pages are in English, German, French, Polish, Finnish, Swedish and Spanish; the other pages are shown in English. The web app is available in the same seven languages. The translations on this site and the translated labels in the apps are machine-drafted, and no native speaker has reviewed the ones on this site yet; [you can help review one](/about/community/).

## Contributing and contact

See [About](/about/), [Contact](/contact/) and the [community](/about/community/).
