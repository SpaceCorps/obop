---
title: "obop REST API and OpenAPI: POST /api/{model}/{command} explained"
description: "A tour of the obop REST API: one POST shape for every command, the generated OpenAPI 3.1 document, filters, bulk calls, status codes and the same commands over MCP."
date: "2026-12-18"
author: "obop"
---

The obop REST API is generated from the modules you have installed, and every instance describes itself as an OpenAPI 3.1 document. This post explains the one call shape behind all of it, `POST /api/{model}/{command}`, the commands every model gets, how filters and bulk calls work, and what the status codes mean. The facts come from the REST reference, the integrations specification and the source code of the repository, and the post says where the API is still early.

## What does every call look like?

Every command is one POST with a JSON body. The model and the command are the two halves of the command id, so `lead.search` is `POST /api/lead/search`. A call needs a bearer token in the `Authorization` header, as defined in [RFC 6750](https://www.rfc-editor.org/rfc/rfc6750), and a JSON content type:

```bash
curl -s -X POST http://127.0.0.1:8080/api/lead/search \
 -H "Authorization: Bearer $AGENT_TOKEN" -H 'content-type: application/json' \
 -d '{"filter":[{"field":"stage","op":"eq","value":"new"}],"limit":10}'
```

The only calls that do not need a token are sign-in, `POST /api/auth/login` and its two-factor step. Sign-in returns a session token valid for 12 hours. A person can also create a scoped agent token with `POST /api/auth/agent-token`, and the token is shown once. The post on [agent tokens, scopes and revocation](/blog/obop-agent-tokens-scopes-and-revocation/) covers that part, and the guide [Use the REST API](/docs/agents/rest/) has worked examples.

<figure style="margin:1.5rem 0">
<img src="/blog/obop-rest-api-and-openapi/docs-agents-rest-page.png" alt="Screenshot of the Use the REST API page of the obop documentation, captured from a local build of the site." width="1376" height="880" loading="lazy" style="max-width:100%;height:auto">
<figcaption>The "Use the REST API" guide, captured from a local build of the site. A real page, not a design preview.</figcaption>
</figure>

## What does an answer look like?

A success is HTTP 200 with a body that has two keys, `value` and `denied`. The value is the result. The `denied` list names the fields this caller may not see, such as `party.tax_id`, so a client never has to guess why a field is missing. Fields that are personal data come back as placeholder tokens for an agent, which the post on [masking personal data](/blog/masking-personal-data-from-ai-agents/) explains.

A command that an agent may only propose answers 202 with `approval_required` and a `plan_id`, and nothing has changed. A person then approves the plan with `POST /api/approve/{plan_id}`. The [approvals documentation](/docs/agents/approvals/) and the post on [how agents propose and people approve](/blog/how-obop-agents-propose-and-people-approve/) describe the flow. Two read endpoints help a client plan ahead: `GET /api/commands` lists what the token may call and whether each command needs approval, and `GET /api/meta` lists the models, readable fields and actions it may see.

<figure style="margin:1.5rem 0">
<img src="/blog/obop-rest-api-and-openapi/diagram-one-call-many-answers.png" alt="Diagram, not a screenshot: a caller with a bearer token sends POST /api/model/command, and the answer is 200 with value and denied, 202 approval required with a plan id, 400 with a reason, or 401, 404, 429 or 503." width="1100" height="420" loading="lazy" style="max-width:100%;height:auto">
<figcaption>A diagram of one call and its possible answers, based on the REST reference. It is not a screenshot.</figcaption>
</figure>

## Which commands does every model get?

Every model gets the same generated commands. For a model called `lead` they are `lead.get`, `lead.list`, `lead.search`, `lead.create`, `lead.update` and `lead.delete`, plus three bulk commands described below. `list` returns an array. `search` takes the same input and returns the rows with a `total` that counts matches before paging. `delete` is refused while another record refers to the record, and an agent only proposes it.

Workflow actions are more commands of the same shape, such as `lead.qualify` or `invoice.post`, with `{"id"}` as input plus any required fields. A governed field such as a stage cannot be set freely: `update` on it runs the matching action, so the rules of the model still apply. The post on the [CRM pipeline](/blog/crm-pipeline-leads/) shows one such state machine.

## How do filters, order and paging work?

Filters are a list of conditions combined with AND, with up to 50 conditions. The operators are `eq`, `ne`, `contains`, `in`, `gt`, `gte`, `lt`, `lte` and `is_null`. Order takes up to five keys, and `limit` runs from 1 to 5000. A condition on a date can carry a bucket such as `month` or `iso_week`, and `search` can compute groups and totals on the server with `aggregate`.

One rule matters for privacy. Filtering and sorting only work on fields the caller can read in clear. A masked field fails with an unknown-field error, so an agent cannot find a hidden value by searching for it. Field values have fixed JSON shapes too: money is a whole number of minor units, a `decimal` is a string such as `"12.50"`, and a datetime is an [RFC 3339](https://www.rfc-editor.org/rfc/rfc3339) instant.

## How do bulk calls work?

Three commands write many records at once: `bulk_create`, `bulk_upsert` and `bulk_delete`, each up to 1,000 rows in one transaction. A call can pass `rows` as JSON or `csv` as the text of a file of up to 1 MiB. Four options make imports safer:

- `mode` is `all_or_nothing` by default, so one bad row creates nothing, or `partial`.
- `dry_run` checks every row and writes nothing.
- `idempotency_key` makes a repeated call return the first answer for 24 hours instead of creating the rows again.
- `source` notes which source id each created record came from, so a second import skips what exists.

Every row gets the same checks as the single command, so a bulk call is refused wherever the single write is. A person may start 12 `bulk_create` calls a minute by default, set with `OBOP_BULK_PER_MINUTE`, and the limit answers 429 with `Retry-After: 60`. The security log lists field names for each changed record. Tracked records also get a [history entry](/docs/reference/rest-api/) that can include permitted old and new values. Bulk upsert does not write a row whose fields already equal the stored ones.

## What is the OpenAPI document?

Each instance serves `GET /api/openapi.json`, an [OpenAPI 3.1](https://spec.openapis.org/oas/v3.1.0) description generated from the installed modules. With a token it lists only the commands that token may use, so a code generator sees the same surface the caller has. The document also advertises the MCP endpoint in an `x-mcp` extension.

The website publishes a copy at `/openapi/instance.json`. The build copies the committed file [web/packages/client/openapi.json](https://github.com/SpaceCorps/obop/blob/main/src/web/packages/client/openapi.json) byte for byte, and a Rust test holds that file to what `obop openapi` writes, as the comments in [openapi.ts](https://github.com/SpaceCorps/obop/blob/main/src/web/apps/site/scripts/lib/openapi.ts) explain. So the published copy is the output of the real generator for a default instance, not a hand-written file. The [integrations specification](https://github.com/SpaceCorps/obop/blob/main/docs/spec/integrations.md) has the longer plan for this area.

<figure style="margin:1.5rem 0">
<img src="/blog/obop-rest-api-and-openapi/docs-rest-api-page.png" alt="Screenshot of the REST API reference page of the obop documentation, captured from a local build of the site." width="1376" height="880" loading="lazy" style="max-width:100%;height:auto">
<figcaption>The REST API reference, captured from a local build of the site. A real page, not a design preview.</figcaption>
</figure>

## What do the status codes mean?

The reference lists them. 200 is success and 202 is approval required. 400 is refused input with the reason in `error`. 401 is a missing, expired or revoked token. 404 covers an unknown, hidden or forbidden command, and it is the same answer on purpose so a caller cannot probe for commands it may not use. 415 is a body that is not JSON. 429 is a sign-in lockout after five failures in a minute, or too many bulk calls. 503 means the database was busy or unreachable, and an `applied` field says whether anything changed, so a client knows if a retry is safe. The meaning of the codes follows [HTTP semantics, RFC 9110](https://www.rfc-editor.org/rfc/rfc9110).

## Is it stable, and what about MCP?

Not yet in the strict sense. There is no version header, and the project plan calls for a dated one. Before version 1.0 the project has promised a deprecation window of at least 12 months before a contract is removed, and obop is below 1.0, so read the [changelog](/changelog/) before an upgrade.

The same commands are also tools over MCP at `POST /mcp`, with the same token, permissions, masking and approvals. `lead.search` becomes the tool `lead__search`. The post [one command, three doors](/blog/one-command-three-doors-cli-rest-mcp/) shows the CLI, REST and MCP side by side, and [Connect over MCP](/docs/agents/mcp/) has the setup.

## What to read next

Open the [REST API reference](/docs/reference/rest-api/) and the [module manifest reference](/docs/reference/module-manifest/), which shows how fields and actions are declared. The [CLI reference](/docs/reference/cli/) covers the command line, and the source is on [GitHub](https://github.com/SpaceCorps/obop). For background on REST in general, see the video [REST API Explained Visually](https://www.youtube.com/watch?v=GcFodlugkBM) from the SeeItFlow channel. It is a general explainer and not about obop.
