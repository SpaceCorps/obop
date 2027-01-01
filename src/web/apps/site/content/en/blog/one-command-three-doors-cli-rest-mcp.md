---
title: "Query a self-hosted CRM with the REST API, MCP and CLI"
description: "Read a sales lead three ways in obop. Compare the JSON, masked contact fields and permissions returned to the same agent."
date: "2026-12-14"
author: "obop"
---

Most business software has a web interface, a separate API and, lately, a separate AI integration, each with its own rules. obop is built the other way round: every capability is one typed command, and the `obop` CLI, the REST API and MCP are three ways in to the same command catalogue. This post shows how a single command looks through each door, what stays the same, and what differs, using the code and docs in the repository and a local build.

## What "one catalogue" means

The [README](https://github.com/SpaceCorps/obop/blob/main/README.md) states the design commitment: "Every capability is a typed command in the `obop` CLI, the REST API and MCP. The web UI is a client of the same commands." The architecture document says the REST, MCP and CLI bindings are generated from the same catalogue, and that only `obop-http` depends on the web framework ([docs/ARCHITECTURE.md](https://github.com/SpaceCorps/obop/blob/main/docs/ARCHITECTURE.md)). The [agents overview](/docs/agents/) puts the consequence in one sentence: REST, MCP and the CLI go through one dispatcher, so an agent has the same permissions, masking and approvals whichever way it connects.

A command id has two halves, a model and a command. `invoice.post` posts an invoice. The same id is written differently on each door, but it is the same command:

| Door | How `lead.search` is written |
| ---- | ---------------------------- |
| REST | `POST /api/lead/search`      |
| MCP  | the tool `lead__search`      |
| CLI  | `obop call lead search`      |

The registry lives in [crates/kernel/obop-registry](https://github.com/SpaceCorps/obop/tree/main/src/crates/kernel/obop-registry), the HTTP binding in [crates/kernel/obop-http](https://github.com/SpaceCorps/obop/tree/main/src/crates/kernel/obop-http) and the MCP binding in [crates/kernel/obop-mcp](https://github.com/SpaceCorps/obop/tree/main/src/crates/kernel/obop-mcp).

## Check one sales lead three ways

Start with [a local CRM and sample data](/blog/self-hosting-obop-docker-postgresql/). Connect all three clients to that instance with the same agent permissions. Use a single test lead or keep the pipeline unchanged while you run the checks.

| Client | Request                                       |
| ------ | --------------------------------------------- |
| CLI    | `obop call lead search limit=1`               |
| REST   | Send `{"limit":1}` to `POST /api/lead/search` |
| MCP    | Call `lead__search` with `{"limit":1}`        |

Compare the first row’s ID, stage and expected revenue. In the example below, the stage is `qualified` and the revenue is `500000` in minor units. Your sample may differ. If the IDs differ, check the instance, permissions and sort order before comparing fields. Mask labels can differ across sessions. Check that the contact stays masked rather than comparing the label numbers.

Ready to try a write? [Follow the invoice approval example](/docs/agents/mcp/) to see what the reviewer can reject.

## Door one: the REST API

Every command is one POST with a JSON body. The [REST page](/docs/agents/rest/) shows the shape: `POST /api/{model}/{command}` with an `Authorization: Bearer` header, answered with `{"denied": [], "value": ...}`. `value` is the result, and `denied` lists field names withheld from this caller.

```bash
curl -s -X POST http://127.0.0.1:8080/api/lead/search \
  -H "Authorization: Bearer $AGENT_TOKEN" -H 'content-type: application/json' \
  -d '{"filter":[{"field":"stage","op":"eq","value":"new"}],"limit":10}'
```

An instance describes itself at `GET /api/openapi.json`, an [OpenAPI](https://spec.openapis.org/oas/v3.1.0) 3.1 document. With a token it lists only the commands that token may use. On our local demo instance, with a token of four groups, it listed 65 paths. Generated clients and published SDKs are planned for a later wave ([docs/spec/integrations.md](https://github.com/SpaceCorps/obop/blob/main/docs/spec/integrations.md)); the OpenAPI document is what you can use today. The longer [REST API reference](/docs/reference/rest-api/) covers filters, paging, bulk calls and every status code.

<figure style="margin:1.5rem 0">
<img src="/blog/one-command-three-doors-cli-rest-mcp/docs-rest-api-reference.png" alt="Screenshot of the REST API reference page of the obop documentation, captured from a local build of the website: the introduction mentions GET /api/openapi.json and the start of the Endpoints table." width="1376" height="880" loading="lazy" style="max-width:100%;height:auto">
<figcaption>The REST API reference in the docs, captured from a local build of this site. A real page, not a design preview.</figcaption>
</figure>

## Door two: MCP

Every obop instance has an MCP server at `/mcp`, and `obop mcp` runs it over stdio. [MCP](https://modelcontextprotocol.io/), the Model Context Protocol, is an open standard that lets AI clients call tools. The [MCP page](/docs/agents/mcp/) says `tools/list` shows one tool per command the token may use, named `<model>__<command>`, for example `party__search`, `lead__create` and `invoice__post`. Each tool has a JSON Schema generated from the model: money and number fields are integers, dates are dates, selects are an enum. One extra read-only tool, `obop__meta`, returns what `GET /api/meta` returns, and the docs say to start there.

Three details of the MCP door are worth knowing, all from the docs:

- It speaks Streamable HTTP with the protocol revisions 2025-11-25, 2025-06-18 and 2025-03-26. The newest revision, 2026-07-28, is stateless, and obop does not implement it yet.
- A session keeps the masking vault, so a mask token such as `NAME_1` means the same thing in every call of the session.
- The browser sign-in (OAuth) for Claude Desktop, claude.ai and Claude Code is built but not tried with those apps; only our own test client and automated tests have used it. The snippets for each client are marked "documented, not tried".

<figure style="margin:1.5rem 0">
<img src="/blog/one-command-three-doors-cli-rest-mcp/docs-connect-over-mcp.png" alt="Screenshot of the Connect over MCP page of the obop documentation, captured from a local build of the website: the heading, the lead sentence and the start of the section Remote MCP: connect by URL." width="1376" height="880" loading="lazy" style="max-width:100%;height:auto">
<figcaption>The Connect over MCP page in the docs. A real page, captured locally.</figcaption>
</figure>

## Door three: the CLI

The [CLI page](/docs/agents/cli/) calls it the simplest way for a shell script or a scheduled job to work with obop. `obop commands` lists what a token may do, and `obop call <model> <command> [key=value ...]` runs a command. We ran this on a local build with the sample data:

```bash
export OBOP_TOKEN=obop_your_agent_token
obop call lead search limit=1
```

```json
{
  "rows": [
    {
      "contact_email": "CONTACT_EMAIL_1",
      "contact_name": "CONTACT_NAME_2",
      "expected_revenue_minor": 500000,
      "id": "01a27588-9e6a-7209-a98c-a6802fa36d57",
      "stage": "qualified",
      "title": "Annual support contract"
    }
  ],
  "total": 1
}
```

The email and the name are mask tokens, and `expected_revenue_minor` is money in minor units, so `500000` is 5,000.00. The CLI differs from the other two doors in three ways the docs spell out. It opens the database directly, so it runs where the database is reachable; for an instance on another server, use REST. Each `obop call` is a separate process, so mask tokens do not carry over between calls. And it can pass text, numbers and booleans, but not a list or an object, so for anything bigger the docs suggest REST with `jq`. The [CLI reference](/docs/reference/cli/) has the full grammar.

## The web app is a client of the same commands

The back office is not a separate system. Its screens are generated from the app's description and call the same commands. In the screenshot below, the Post button on a draft invoice runs `invoice.post`, the command an agent can only propose.

<figure style="margin:1.5rem 0">
<img src="/blog/one-command-three-doors-cli-rest-mcp/back-office-invoice-post-button.png" alt="Screenshot of the obop back office on a local build with sample data: the Invoicing app lists one draft invoice for 1,200.00 euros and its side panel shows the state Draft, a Post button and a Print button." width="1920" height="1140" loading="lazy" style="max-width:100%;height:auto">
<figcaption>The Invoicing app in the back office of a local build with sample data. A real screenshot.</figcaption>
</figure>

## What is the same on every door

Because the checks sit in the command layer and not in each binding, three things hold on every door:

1. **Permissions.** The token carries permission groups, and a command the token may not use is not listed and answers like a command that does not exist (a 404 over REST).
2. **Masking.** Personal data comes back as tokens and sensitive fields are withheld and named. See the [masking page](/docs/agents/masking/).
3. **Approval.** A command marked as needing approval is only proposed by an agent: REST answers `202` with a plan id, MCP returns `approval_required`, and the CLI prints `ApprovalRequired`. The earlier post [How obop lets AI agents propose and people approve](/blog/how-obop-agents-propose-and-people-approve/) walks through that loop.

On our local run, a token with four groups saw 49 commands through `GET /api/commands`. Those numbers depend on the installed modules and the groups, so treat them as a sample.

## What is not the same

The doors differ in transport, not in rules. REST needs a running server. MCP rate limits requests per token (600 a minute by default, set with `OBOP_MCP_RATE_PER_MINUTE`), and other REST calls have no per-token limit, according to the [safety page](/docs/agents/safety/). The database refusals, such as `storage_busy`, are an HTTP 503 with `Retry-After` over REST and MCP over HTTP, and exit status 75 in the CLI. In every case the answer says what became of the call's changes, and the docs say to read the records before repeating a write when part of it was applied.

If you want a refresher on what a REST API is, IBM Technology has a short explainer, [What is a REST API?](https://www.youtube.com/watch?v=lsMQRaeKNDk). It is a third-party video about REST in general, not about obop.

## What to read next

Start with [Create an agent token](/docs/agents/tokens/), then try one command on each door against a local instance, as in [Getting started](/docs/getting-started/). The [Invoicing app page](/apps/invoicing/) lists the commands that matter for invoices, and the [roadmap](/roadmap/) says what is built and what is planned. The source is in the [obop repository](https://github.com/SpaceCorps/obop).
