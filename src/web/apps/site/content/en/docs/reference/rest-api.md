---
title: "REST API reference"
description: "obop's REST API: sign in, agent tokens, commands, meta, the generated get, list, search, create, update and delete endpoints, workflow actions, approvals, filters, errors and status codes."
---

The REST API is generated from the installed modules. Each instance describes itself at `GET /api/openapi.json` (OpenAPI 3.1; with a token it lists the commands that token may use). This page covers the main endpoints, not every route. The endpoints in the tables below take JSON bodies, and all of them except sign-in (`/api/auth/login` and `/api/auth/login/mfa`) need a bearer token.

```text
Authorization: Bearer obop_...
Content-Type: application/json
```

## Endpoints

| Method and path               | Purpose                                                                                                                                                                                                                                                                                                           |
| ----------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `POST /api/auth/login`        | Body `{"username","password"}`. Returns `{"token"}`, a session token valid for 12 hours. An account with two-factor gets `{"mfa_required":true,"mfa_token":...}` instead: finish with `POST /api/auth/login/mfa` (`mfa_token` and `code` or `recovery_code`). `401` for wrong credentials, `429` when locked out. |
| `POST /api/auth/agent-token`  | Body `{"scopes":[...],"label":"..."}`. A person creates a scoped agent token. Returns `{"token"}` once.                                                                                                                                                                                                           |
| `GET /api/commands`           | The commands this caller may use: `{"commands":[{"id","description","needs_approval"}]}`.                                                                                                                                                                                                                         |
| `GET /api/meta`               | The modules, models, readable fields and actions this caller may see. Drives the web app.                                                                                                                                                                                                                         |
| `POST /api/{model}/{command}` | Runs a command. The body is the command input.                                                                                                                                                                                                                                                                    |
| `POST /api/approve/{plan_id}` | A person approves a proposed plan.                                                                                                                                                                                                                                                                                |

Administrators also manage people over REST (a signed-in administrator's session; an agent token gets `404`, and proposes the same changes through the `user_account` commands instead):

| Method and path                                                   | Purpose                                                                                                                                                                                                                       |
| ----------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `GET /api/auth/groups`                                            | The permission groups that can be given: `{"groups":[...]}`.                                                                                                                                                                  |
| `GET /api/auth/users`                                             | The accounts, with groups, status, two-factor and sessions. Never a hash.                                                                                                                                                     |
| `POST /api/auth/users`                                            | Create a person: `{"username","groups":[...],"password"?,"must_change_password"?}`. Without a password the answer carries `temporary_password`, once. The person must choose their own at the first sign-in.                  |
| `POST /api/auth/users/{name}/groups`                              | `{"groups":[...]}` replaces the groups. Answers `{"before","after","added","removed","changed"}`. Takes effect at the person's next request. Refused: unknown groups, one's own administrator access, the last administrator. |
| `POST /api/auth/users/{name}/offboard`                            | `{"note"?}` disables the account and revokes its sessions, agent tokens and connected apps for good: `{"revoked_sessions","revoked_agent_tokens","revoked_apps"}`.                                                            |
| `POST /api/auth/users/{name}/disable`, `enable`, `reset-password` | Disable, enable, or set a temporary password (`{"password"}`).                                                                                                                                                                |

Instances also serve the web app from `/`. The control plane serves its own endpoints under `/api/platform/` (sign-up, sign-in, instances); they are used by the sign-up app and are not covered here. It also publishes `GET /api/releases` (the core releases an instance's _Updates_ page reads) and three endpoints that only an instance's update token opens (`/api/platform/update/status`, `start`, `rollback`); the token can ask for a published version and nothing else.

On an instance, administrators update modules with `POST /api/module/upgrade` (`{"id": ...}`), `/api/module/upgrade_all` and `/api/module/rollback`, and the instance itself with `POST /api/instance_update/check`, `status`, `start` (`{"version": ...}`) and `rollback`. Agents only propose the changing ones (a `202` with a `plan_id`).

## Command responses

Success: `200` with

```json
{"denied": ["party.tax_id"], "value": { ... }}
```

`denied` lists the field names this caller may not see. Needs approval (for an agent): `202` with `{"approval_required":true,"plan_id":"..."}`.

## Generated commands

Every model gets these. For model `lead`:

| Command            | Input                                         | Result                                                                                |
| ------------------ | --------------------------------------------- | ------------------------------------------------------------------------------------- |
| `lead.get`         | `{"id"}`                                      | The record.                                                                           |
| `lead.list`        | optional `filter`, `order`, `limit`, `offset` | An array of records.                                                                  |
| `lead.search`      | same as list                                  | `{"rows":[...],"total":N}`, where `total` counts matches before `limit` and `offset`. |
| `lead.create`      | the fields                                    | The new record, with its `id`. Governed fields start at their first option.           |
| `lead.bulk_create` | `rows` or `csv`, see below                    | A report: how many were created, which rows failed, and the ids.                      |
| `lead.update`      | `{"id", ...fields}`                           | The updated record. Changing a governed field runs the matching action.               |
| `lead.delete`      | `{"id"}`                                      | `{"id"}`. Refused while another record refers to it. Agents only propose it.          |
| `lead.bulk_upsert` | `rows` or `csv`, `key`, see below             | A report: how many were created, updated and unchanged, and the ids.                  |
| `lead.bulk_delete` | `ids` or `rows`, `key`, see below             | A report: how many were deleted and how many were missing. Agents only propose it.    |

## Read a record’s change history

For a tracked model use `POST /api/lead/history` with `{"id":"…","limit":20}`. Entries come newest first. For the next page, send the last `seq` as `after`. The maximum page size is 200. You need current read access to the record and each field. Only administrators can read the history of deleted records.

Each entry identifies the actor and time. `changed` lists the names of visible fields that changed. The `values` object can include `before` and `after` for stored, non-personal `select`, `bool` and integer `number` fields with class `none`. For example, a quantity change can return `"values": {"qty": {"before": 2, "after": 3}}`. Either side can be absent. Other fields appear by name only. Agents always receive `"values": {}`.

## Export a business

The owner needs a personal session less than five minutes old and a direct `api.export_owner` grant. Call `POST /api/business/export` with `{}`. Poll `/api/business/status` with the returned `id`. Once ready, use `/api/business/download` with that `id` and `part` from zero through `chunks - 1`. Decode the base64 `data` of each response separately and concatenate the bytes in order. Check the archive against the returned SHA-256 digest. Use the same session throughout. The downloaded TAR contains sensitive data across roles and is unencrypted.

## Create many records

`POST /api/{model}/bulk_create` creates up to 1,000 records in one call (an agent token needs the same scope as for `create`, and approval exactly where `create` would). Give `rows` or `csv`:

```json
{
  "rows": [{ "title": "First" }, { "title": "Second", "stage": "new" }],
  "mode": "all_or_nothing",
  "dry_run": false,
  "idempotency_key": "import-2026-10-24"
}
```

| Input                   | Meaning                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        |
| ----------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `rows`                  | A list of objects of field names and values, as for `create`. At most 1,000.                                                                                                                                                                                                                                                                                                                                                                                                                   |
| `csv`                   | Instead: the text of a CSV file (UTF-8, `,` or `;`, at most 1 MiB, a header of field names). References are record ids; `number` cells are whole numbers and `money` cells minor units (no decimal point); a `decimal` cell is written with a point (`12.50`) and is rounded where the field declares a rounding mode, an error where it does not; a `datetime` cell is an RFC 3339 instant with an offset or `Z`; an empty cell leaves the field out; image and file fields are not accepted. |
| `mode`                  | `all_or_nothing` (default): one bad row creates nothing and the call answers `400` naming the first rows. `partial`: the good rows are created and the answer lists the bad ones.                                                                                                                                                                                                                                                                                                              |
| `dry_run`               | Check every row and write nothing. The answer is the full report, even in `all_or_nothing` mode.                                                                                                                                                                                                                                                                                                                                                                                               |
| `source`, `on_existing` | `source` is `{system, table, ids}` with one source id per row: each created record is noted as coming from that id, and a row whose id already points to a record that still exists is not created again but reported in `already_imported` (`on_existing`: `skip`, the default) or refused as a bad row (`error`).                                                                                                                                                                            |
| `idempotency_key`       | Up to 128 visible characters you make up. Repeating the call with the same key and the same rows returns the first answer (`replayed: true`) for 24 hours instead of creating the rows again; other rows with the same key are refused. The key belongs to the person who used it.                                                                                                                                                                                                             |

Every row is checked exactly as `create` checks a record, and everything is written in one transaction. The answer:

```json
{
  "value": {
    "ok": true,
    "dry_run": false,
    "mode": "all_or_nothing",
    "source": "rows",
    "total": 2,
    "created": 2,
    "failed": 0,
    "errors": [],
    "errors_truncated": false,
    "ids": ["01...", "01..."],
    "replayed": false
  }
}
```

`ids` follows the order of the rows (`null` for a row that was not created); with `dry_run` the count is `valid` and there are no ids; `errors` lists at most 100 problems as `{row, line?, error}`, `line` being the line of a CSV file. A person may start `OBOP_BULK_PER_MINUTE` calls a minute (default 12). Limits: no remapping of ids and no reference from one row to another row of the same call, no images or files.

## Update or delete many records

`POST /api/{model}/bulk_upsert` creates or updates up to 1,000 records in one transaction. `key` is `id` (the default) or a list of field names that is, as a set, one unique rule of the model. With `key` `id`, each row names a record that exists and updates it; an unknown id is refused and nothing is created under an id you chose. With a natural key, a row whose key is stored updates that record and any other row creates one; two rows with one key are refused. Give `rows` or `csv`, and `mode`, `dry_run` and `idempotency_key` as for `bulk_create`.

```json
{
  "key": ["code"],
  "rows": [
    { "code": "A-1", "title": "First" },
    { "code": "A-2", "title": "Second" }
  ],
  "idempotency_key": "publish-2026-11-30"
}
```

The answer has `created`, `updated`, `unchanged` and `failed` counts, `outcomes` and `ids` in the order of the rows, `errors` and `replayed`. A row whose fields all equal the stored ones writes nothing: no history entry and no audit entry, and it counts as `unchanged`. For an agent, a row that holds a field the agent is shown masked counts as `updated` whatever it holds, so the counts cannot be used to guess a masked value.

`POST /api/{model}/bulk_delete` deletes up to 1,000 records in one transaction: `ids` (with `key` `id`), or `rows` of objects that hold the key fields and nothing else. A record that is not there, or that the caller may not see, is counted as `missing`. A record that another record refers to is refused. The check reads what is stored, not what the call deletes, so a tree goes leaves first: a parent and its child in one call is refused for the parent, and the child goes in a call of its own before. An agent only proposes the call, as it does `delete`.

Every row gets the checks of the single command, and the guards of the model's `create`, `update` and `delete` run for every row, so a bulk call is refused exactly where the single write is. A model whose single command is wrapped or handled by its own module refuses the bulk command, and the refusal says to use the single one. Each changed record gets a security log entry with field names only. Tracked records also get a [history entry](#read-a-record-s-change-history) under the same field and value rules as a single write. The rate limit is the one of `bulk_create`.

A model that its package marks `read_only = true` refuses all six writing commands (`create`, `bulk_create`, `update`, `delete`, `bulk_upsert`, `bulk_delete`) and its actions to everyone except an account that holds the model's write group by name, the publisher that keeps it up to date. An administrator is refused with `403` and `{"error":"...","code":"denied","hint":"..."}`; `/api/meta` says `read_only: true` for the model and leaves out the writes the caller may not make, and the OpenAPI document does not list them for that caller.

Each workflow action is one more command: `lead.qualify`, `invoice.post`. Input is `{"id"}`, plus any `required` fields it needs.

## Filters, order and paging

```json
{
  "filter": [
    { "field": "stage", "op": "in", "value": ["new", "qualified"] },
    { "field": "expected_revenue_minor", "op": "gte", "value": 100000 }
  ],
  "order": [{ "field": "expected_revenue_minor", "dir": "desc" }, { "field": "title" }],
  "limit": 50,
  "offset": 100
}
```

- Conditions are combined with AND; at most 50.
- Operators: `eq`, `ne`, `contains` (case-insensitive substring, text only), `in` (up to 1000 values), `gt`, `gte`, `lt`, `lte` (not for `bool` or `ref`), `is_null`. `ne` also matches records where the field is empty; other operators never match an empty value.
- `order`: up to 5 keys, `dir` `asc` (default) or `desc`; empty values sort last.
- `limit` 1 to 5000 (default: no limit), `offset` 0 or more.
- `id` can be used as a field. Unknown keys, operators or malformed values are `400`.
- `list` and `search` also take `lang`, a BCP-47 language tag for the order of text. `search` also takes `aggregate`, groups and totals computed on the server (with `filter` only, not `order`, `limit` or `offset`).
- A condition on a `date` or `datetime` field may carry a `bucket` (`day`, `week`, `iso_week`, `month`, `quarter` or `year`) and, for a datetime, a `zone` (an IANA name); `value` is then the period's label, such as `2026-04` or `2026-W15`.
- Filtering and sorting only work on fields the caller can read in clear. Other fields fail with `unknown field <model>.<field>`.

## Field values

| Kind               | JSON                                                                                                                                                                                                |
| ------------------ | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `text`, `longtext` | string                                                                                                                                                                                              |
| `number`           | integer (no floats)                                                                                                                                                                                 |
| `money`            | integer in minor currency units: 12.34 is `1234`                                                                                                                                                    |
| `date`             | `"YYYY-MM-DD"`, a real calendar date                                                                                                                                                                |
| `decimal`          | an exact decimal as a **string** with the field's digits: `"12.50"`, never a JSON number; at most 80 characters and 38 significant digits, also where the field rounds on import                    |
| `datetime`         | an instant as RFC 3339 text with an offset or `Z`; answered in UTC as `"2026-03-29T01:30:00.000000Z"`                                                                                               |
| `bool`             | `true` or `false`                                                                                                                                                                                   |
| `select`           | one of the field's options                                                                                                                                                                          |
| `image`, `file`    | the id of an uploaded file (64 lowercase hex characters, its SHA-256): send the raw bytes, with the file's `Content-Type`, to `POST /api/blobs?field=model.field` first and use the `id` it answers |
| `ref`              | the id of an existing record of the target model                                                                                                                                                    |

## Status codes

| Code | Meaning                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| ---- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 200  | Success.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         |
| 202  | Approval required; nothing changed.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                              |
| 400  | Input refused. `{"error":"..."}` says why.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       |
| 401  | Missing, unknown, expired or revoked token; or wrong sign-in.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    |
| 403  | A limited session that must first set up two-factor (`mfa_enrolment_required`) or change a temporary password (`password_change_required`): `{"error":"...","code":"...","hint":"..."}`, and the hint names the call to make. Also a refused cross-origin preflight when `OBOP_ALLOWED_ORIGINS` is set.                                                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| 404  | Unknown, hidden or forbidden command; unknown plan. Indistinguishable on purpose.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                |
| 409  | A call that needs records that have not all arrived yet: `{"error":"...","code":"incomplete","hint":"..."}`. Nothing was changed, and the same call can be repeated until they have (the built-in `mileage` module returns it from `end`).                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       |
| 415  | Body sent with a `Content-Type` other than `application/json` (a command call with no `Content-Type` at all is read as `{}`).                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    |
| 429  | Sign-in lockout (five failures, one minute): `{"error":"..."}`. Or more `bulk_create` calls in a minute than `OBOP_BULK_PER_MINUTE` allows (default 12): `{"error":"...","code":"rate_limited","hint":"..."}` with `Retry-After: 60`. Nothing was changed; a repeat of a call that was already answered is not counted.                                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| 503  | The database was busy, unreachable or too slow: `{"error":"storage_busy"}`, `storage_unavailable` or `storage_timeout`, with a `Retry-After` header (seconds) and an `applied` field (also the `X-Obop-Applied` header): `none` means nothing was changed, retry; `unknown`, sent only after `storage_unavailable`, means a change in flight may or may not have been applied, so read before you repeat a write; `partial` means the request committed a change and a step it needed was refused (after trying again), so do not repeat it blindly: read the records it touched and finish or undo the rest. A request that had committed a change and lost only an optional step, such as the read-back of what it wrote, keeps its own answer. Every operation can answer it. |

## MCP

The same commands are also exposed as MCP tools at `POST /mcp` (Streamable HTTP, protocol revisions 2025-11-25, 2025-06-18 and 2025-03-26), with the same bearer token, permissions, masking and approvals. A command `lead.search` is the tool `lead__search`; its input is the REST body, described by a JSON Schema generated from the model. An approval-required step is a normal result with `"status": "approval_required"` and a `plan_id` instead of HTTP 202; a refused input is a tool result with `isError: true` instead of HTTP 400; a hidden or unknown tool is a JSON-RPC error instead of 404. The OpenAPI document advertises the endpoint in `x-mcp`, and `GET /api/meta` in a `Link` header (`rel="mcp"`). Setup, limits, discovery documents and client configuration: [Connect over MCP](/docs/agents/mcp/).

## Versioning

There is no version header yet; the project plan calls for a dated one. Before version 1.0 the project has promised a deprecation window for the REST API and MCP: a contract is deprecated for at least 12 months before it is removed. obop is below version 1.0, so check the [changelog](/changelog/) before you upgrade.

See [Use the REST API](/docs/agents/rest/) for worked examples and the [module manifest reference](/docs/reference/module-manifest/) for how fields and actions are declared.
