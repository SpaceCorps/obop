# Hosted obop for everyone, AI-native (D110, PROPOSED)

Status: PROPOSED, written 2026-12-19 from the owner's chat request ("create the B2C model ... one-click create their own instances ... AI tokens per tier through the SpaceCorps llmproxy ... an AI agent with full capability of all modules ... an onboarding slider for how much the agents do"). Not ratified. It **amends** D18 ("no hosted credits") and OR-2/OR-22 (only paid thing = dedicated servers) **for the hosted service only**. The software stays Apache-2.0 and free; every AI feature works on a self-hosted instance with the operator's own key (BYOK) and no tier.

Positioning: obop is the AI-native Shopify / Odoo: one business on one data model, run with an agent that holds every module's command surface.

## 1. Plans (one table: `crates/kernel/obop-platform/src/plans.rs`, mirrored by `web/apps/site/data/plans.ts`)

EUR, excluding VAT, per month, prices end in 9 (OR-22 style). The AI allowance is enforced as a USD cap on the instance's LiteLLM key (`max_budget`, `budget_duration = 30d`), because LiteLLM meters money. The token figure is the cap converted at the blended price of the plan's default model (Haiku 5.5, $0.10 in / $0.50 out per MTok, assume 4:1 in:out = $0.18 per MTok) and is shown as "about N tokens"; a stronger model uses the cap faster. Cost to us stays at or below roughly one third of the price.

| id | name | price | instances | AI cap (USD / 30d) | about tokens | models on the key | rpm |
|---|---|---|---|---|---|---|---|
| `solo` | Solo | 19 | 1 | 4 | 20 M | haiku | 30 |
| `team` | Team | 49 | 1 | 12 | 65 M | haiku, sonnet | 60 |
| `business` | Business | 129 | 3 | 35 | 190 M | haiku, sonnet, opus | 120 |

Model names are the proxy's names (`claude-haiku-5-5`, `claude-sonnet-5-5`, `claude-opus-5-5`). Every plan has every module; plans differ only in AI allowance, model access, instance count and rate limit (no held-back feature, OR-2). Dedicated servers (OR-22 table) stay as an upgrade, unchanged.

## 2. Control plane (B2C one click)

1. `GET /api/platform/plans` returns the table above (public).
2. `POST /api/platform/instances` body `{name, plan, autonomy?}`.
   - Billing configured (`OBOP_STRIPE_SECRET_KEY`, `OBOP_STRIPE_WEBHOOK_SECRET`, `OBOP_STRIPE_PRICE_<PLAN>`, `OBOP_PUBLIC_URL`): the record is created with status `awaiting_payment`, a Stripe Checkout session (mode `subscription`, `client_reference_id` = instance id, metadata plan) is made, and the reply is `{instance, checkout_url}`. The browser goes to Stripe and returns to `/app/`.
   - `POST /api/platform/stripe/webhook` (signature checked, replays ignored by event id): `checkout.session.completed` and `invoice.paid` move `awaiting_payment` to `provisioning` and start the provisioner; `invoice.payment_failed` marks `past_due`; `customer.subscription.deleted` suspends the instance (status `suspended`, data kept 30 days) and blocks the AI key; `customer.subscription.updated` applies a plan change (key update, see 3).
   - Billing not configured: instance is provisioned at once with the chosen plan and no charge. Only for local use and tests; the platform logs a loud line at start. Stripe test mode only until the owner says otherwise.
3. `POST /api/platform/instances/{id}/billing-portal` returns a Stripe customer portal URL. `POST /api/platform/instances/{id}/plan` `{plan}` changes plan (portal or API; key limits follow).
4. One-click means: sign up, pick a plan, pay, get the URL. The sign-up email and password already seed the first administrator (existing behaviour). The `autonomy` chosen in the first-run slider (section 4) is passed to the instance.
5. Record fields added to `platform_instance`: `plan`, `stripe_customer`, `stripe_subscription`, `ai_key_id`, `autonomy`, `paid_until`. The cap `MAX_INSTANCES_PER_ACCOUNT` becomes the plan's instance count.

## 3. AI through the SpaceCorps llmproxy (`D:/git/SpaceCorps/litellm-proxy`, LiteLLM, Sliplane)

- Settings of the control plane: `OBOP_LLMPROXY_URL` (the proxy's address), `OBOP_LLMPROXY_MASTER_KEY` (admin calls, sealed or env, never logged or echoed). Both unset: instances get no AI key and the agent shows "AI is not set up" (BYOK still works).
- At provisioning the control plane calls `POST {url}/key/generate` with `key_alias = "obop-<slug>"`, `models`, `max_budget`, `budget_duration = "30d"`, `rpm_limit`, `max_parallel_requests = 4`, `metadata = {instance, plan, owner_hash}` (no email, no name). It stores `ai_key_id` (the proxy's key id or token hash, not the secret) and gives the secret to the instance only as environment: `OBOP_AI_BASE_URL`, `OBOP_AI_KEY`, `OBOP_AI_MODEL` (plan default), `OBOP_AI_MODELS` (comma list), `OBOP_AI_PLAN`, `OBOP_AI_AUTONOMY`.
- Plan change: `POST /key/update`; suspension: `POST /key/block`; deletion: `POST /key/delete`. Failures are retried by a job and never leave a running instance with a key that outlives its subscription.
- The proxy's `upperbound_key_generate_params` (20 USD, 120 rpm today) must be raised for `business`; this is a change to the SpaceCorps proxy repository and is listed as an operator step, not made here.
- `GET /api/platform/instances/{id}/ai-usage` returns `{spend_usd, cap_usd, approx_tokens_used, approx_tokens_cap, resets_at}` from `GET /key/info`.
- Self-hosters: the same four variables point at any OpenAI/Anthropic-compatible endpoint with their own key. No tier applies.

## 4. The agent inside an instance (new crate `crates/kernel/obop-agent`, routes in `obop-http/src/ai.rs`)

Principle (D18, D80): the agent is a principal that uses the command catalogue and nothing else. Each chat turn runs as the signed-in person narrowed to the autonomy level's groups, through the one `Dispatcher`, so permissions, masking, field limits, audit and approvals are the ordinary ones. No path exists that a person could not take.

**Tools.** Generated per turn from `Dispatcher::meta(Surface::Mcp, principal)`: the same `<model>__<command>` tools the MCP server lists (so every installed module, now and later), plus `obop__meta`. Large catalogues use a two-step "search tools, then call" to keep the prompt small. Results pass through the same masking. **Exposure is structural:** a command that needs an administrative or approving group is never a tool (the predicate `obop_commands::devices::never_for_mobile`, the one that keeps those groups off a phone's token: `platform.*`, `*.admin`, `*_admin`, `*.manager`, `*.approver`, `*.officer`, `*.designer`, `*.reviewer`, `*.publisher`, `*.preparer`, `*.owner` and a list of named groups), so the data-flow controls, plans, people, keys and every module behind such a group are out of the agent's reach by what they need and not by a list of model names that someone has to keep; a short list of models behind plain user groups (users, keys, tokens, connections, billing, HR, credit scoring, the agent's own chats) is excluded by name as a second line. A person's own administrative rights are theirs to use; the agent does not borrow them.

**Autonomy slider (four stops, same words as riorec's access slider so the products agree).**

| level | label | what the agent may do |
|---|---|---|
| 0 | Read only | reads and answers; no write command is offered |
| 1 | Read and draft | also creates and edits draft records; nothing is posted, sent or paid, and no status is moved (an `update` that names a status field of its model is the action that moves it, and an action is not offered at this level) |
| 2 | Assistant (default) | proposes every change; each proposal waits in the approvals inbox (D97) until a person approves |
| 3 | Full | draft-effect writes apply at once; commit and external effects still become proposals, and so does an `update` that names a status field; an agent never approves a plan and never touches users, keys, tokens or billing |

Stored in the instance settings (`setting.update`, key `ai.autonomy`), changeable later in Customize and from chat ("be more careful"). The first-run slider sets it. The hard floors of ai.md 4.3 are enforced as far as the code goes, and no further: (a) a command behind an administrative or approving group is never offered, at any level; (b) deletes, actions and anything that needs approval are commits, which are not offered at levels 0 and 1 and are plans at levels 2 and 3, and a status moved through `update` is counted as its action. **Not built:** the `money_and_payee` class. Nothing marks a field as a payee, a bank account or a credit limit, so a plain create or update of such a field behind a plain user group is a draft and applies at once at levels 1 and 3; the only protection is that the bundled models keep such fields behind manager or approver groups (rule a). Nor is there a destructive class beyond `delete` and `bulk_delete`. DEPLOY.md "The agent" says the same in operator words.

**Chat sessions and history.** Records `ai_session` (`id`, `owner`, `title`, `created_at`, `updated_at`, `archived`) and `ai_message` (`id`, `session`, `role` user|assistant|tool, `content`, `tool_calls`, `plan_ids`, `usage`, `created_at`), readable and writable only by their owner (row rule on `owner`; administrators get no read of other people's chats). Titles are made from the first message. History is searchable (`ai_session.search`), sessions can be renamed, archived and deleted (delete is real). Messages are kept as the person typed them; what the agent read is stored masked, as mask tokens (`CONTACT_NAME_1`), and the owner reads the values back from the chat's own vault: one sealed record per chat (`obop_ai_vault`, no model, route or tool; sealed under the key ring, deleted with the chat) that every turn of the chat loads and extends, so that a token means one value for the whole chat. `ai_message.list|get|search`, the `preview` of the chat and the reply of `ai.send` restore the tokens for the owner; the model only ever gets tokens. DEPLOY.md "The agent" has the details and the limits.

**Commands (CLI, REST, MCP parity, OR-4):** `ai_session.create|get|list|search|update|delete`, `ai_message.list`, `ai.send` (`session`, `text` → the new messages, tool calls and any `plan_id`s created), `ai.status`, `ai.autonomy.get|set`. REST: `POST /api/ai_session/...`, `POST /api/ai/send`. Streaming (SSE) is a later step; the MVP returns the finished turn.

**Model calls.** `obop-agent` talks to `OBOP_AI_BASE_URL` with the Anthropic Messages shape (`POST {base}/v1/messages`, `x-api-key`, `anthropic-version`), the way the proxy is called elsewhere, with tool use. A turn is capped (steps, tokens, seconds, and 8 tool calls in a step); the caps are read after every answer and before every tool, the notice names the cap that was hit, and an answer that passes the token or time cap runs none of its tools; the proxy's budget error shows the person "this month's AI allowance is used", not a stack trace. It is recognised by its body (LiteLLM's `budget_exceeded` markers) at any status: the pinned proxy (LiteLLM 1.106.2) answers 422, older ones or another `budget_exceeded_status_code` 429 or 400. The provider's own limits (an Anthropic spend limit, an empty credit balance, rate limits, overload) are never the customer's allowance: they answer "The AI service is unavailable. Try again later." A call that may pass (408, 429, 5xx, a timeout) is retried once, after the `Retry-After` when it is at most 5 seconds. DEPLOY.md "The agent" has the full table. The system prompt states the autonomy level, that proposals need approval and how to treat what a tool returns; it says "this business" and "the person who is signed in" and names nobody (no account name, which is the sign-up e-mail address on a hosted instance, no display name, no role); it never contains secrets. Tool output is untrusted text (prompt injection): it is wrapped and marked as data, and a model-proposed write is checked by the dispatcher, not by the model.

**Off switches (D18).** `OBOP_AI=off` or the setting `ai.enabled=false` removes the button and the commands' effect; per-module off is a list `ai.disabled_modules`. **Data flows.** The calls to the model are data flows of the instance: the flow policy of the connectors (the master switch and the operator's list of hosts) is read before each call, the first of a turn and every step after it, and an unreadable policy, a policy that is off or a list that does not name the model's host stops the call (`status: disabled`, nothing is created or sent). The flow log, the record of processing, `eu_only` and the agreement check are not applied to the agent yet (DEPLOY.md "The agent"). HR and credit-scoring models are excluded from the tool list by default.

## 5. Back office

- Top bar: an AI button (sparkle icon) next to the account menu in `Chrome.tsx`, left of or beside the approvals button. It opens a right-hand panel (sheet) with: new chat, the session list with search (full history, grouped by day), the conversation (messages, collapsible tool-call steps, proposal cards with a link to `#/approvals`), a composer, the autonomy chip (click to change), and the allowance meter on hosted instances. Keyboard: `Ctrl/Cmd+J` toggles it. Full-screen page `#/ai` for the same thing.
- Words in `ai/words.ts` through `t()`, seven languages as for the rest (machine-drafted stays marked as in other areas), accessible (focus trap, live region for new messages), tokens-only styling (`docs/UI-GUIDELINES.md`).
- First run: `SetUp.tsx` (self-hosted first administrator) and the hosted first sign-in show a short onboarding step "How much should your agents do for you?" with the slider of the four stops (a Radix-style accessible slider, ends "Most restricted" and "Most freedom", each stop with its sentence) and a default of Assistant. The answer goes to `ai.autonomy.set`. The existing `SetupCard` gets a step "Choose how much the agent does" that ticks itself when the setting exists.
- Storybook stories for the panel, session list, proposal card and slider.
- Sign-up app (`web/apps/platform`): plan picker (three cards from `plans`), name, slider, "Pay and create" (redirect to Stripe), progress as today, billing portal link per instance, AI allowance bar.

## 6. Not in this slice (stated, not hidden)

Live Stripe keys, tax/VAT handling (Stripe Tax is the plan), invoices in obop's own accounting, DPA and terms for hosted users (OR-22 open items), abuse and sanctions screening, the real proxy upper bound change, streaming responses, voice, per-user sub-allowances inside an instance. Nothing here is charged or deployed by the build; the owner turns it on.
