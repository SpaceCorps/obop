---
title: "Connectors and webhooks in obop: GDPR-minded data flows"
description: "How obop connectors send and receive data: one outbound gate, a recorded legal basis, field allowlists, pseudonyms, signed webhooks and a log without payloads."
date: "2026-12-21"
author: "obop"
---

Connectors and webhooks are how an obop instance exchanges data with other systems, and the Connectors app sends every one of those flows through a single gate. This post explains what that gate checks, how webhooks in and out work, what the catalogue says is really finished, and where responsibility stays with you. The facts come from the connectors design document and the concept page in the repository. The controls support GDPR compliance. They are not legal advice and not a certification.

## What does the Connectors app do?

Open **Connectors** from the app launcher and you get a catalogue of services. The [Connectors app page](/apps/connectors/) lists it as stable at version 0.2.3 on the site build used for this post. The [concept page](/docs/concepts/connectors/) describes the idea: connecting a system is where an instance can leak, so webhook, REST and CSV flows, in and out, all pass one gate.

The catalogue is honest about maturity. A service is marked **Working** when it is implemented and tested end to end against a local counterpart: webhook send, webhook receive, REST API pull and CSV export. It is marked **Generic adapter** when a generic engine is configured for it (Slack, Stripe, GitHub, DocuSeal, Google Drive, Zapier, Make, n8n) and tested locally, not against the service itself. It is marked **Definition only** for Google and Microsoft calendar and contacts, which need your own OAuth client and where nothing runs yet.

<figure>
<img src="/blog/connectors-webhooks-and-gdpr-data-flows/apps-connectors-page.png" alt="Real screenshot of the obop site built locally: the Connectors app page showing maturity Stable, version 0.2.3 and a note that the controls support GDPR compliance." width="1200" height="800" style="max-width:100%;height:auto">
<figcaption>Screenshot of the Connectors app page from a local build of this site.</figcaption>
</figure>

## What is the gate?

For outbound data the design document ([docs/CONNECTORS.md](https://github.com/SpaceCorps/obop/blob/main/docs/CONNECTORS.md), decision D54 in [DECISIONS.md](https://github.com/SpaceCorps/obop/blob/main/docs/DECISIONS.md)) names a function, `Egress::prepare`, in the crate [obop-connectors](https://github.com/SpaceCorps/obop/tree/main/src/crates/kernel/obop-connectors). It refuses, with a reason that is also logged, unless all of these hold:

- the instance's master switch is on;
- the provider can send in this direction and the connection is in the `connected` state;
- an active consent record exists and covers the data classes of the fields that would leave;
- the allowlist for the model is not empty. An empty allowlist sends nothing;
- if personal data would leave, the agreement with the provider is recorded (on by default), and, if the instance is set to EU-only, the provider is adequate;
- the rate cap and the volume cap hold, with at most 1,000 rows per flow.

The gate fails closed. The usage read, the pseudonym map and the log row are written before anything is sent, and when the store refuses one of them the flow does not happen. The source is in [egress.rs](https://github.com/SpaceCorps/obop/blob/main/src/crates/kernel/obop-connectors/src/egress.rs).

<figure>
<img src="/blog/connectors-webhooks-and-gdpr-data-flows/diagram-connector-gate.png" alt="Diagram, not a screenshot: a flow passes the Egress::prepare checks, then the treatment by data class, then reaches the recipient with one log row per flow." width="1200" height="630" style="max-width:100%;height:auto">
<figcaption>A diagram drawn for this post from sections 1 and 2 of docs/CONNECTORS.md.</figcaption>
</figure>

## How are fields treated?

Every field has a data class, set in the model ([data classes and masking](/docs/concepts/data-classes-and-masking/) explains them). The default treatment depends only on the class and whether the field is personal data. Secrets never leave, and the owner cannot change that. Confidential HR, special category and financial data are withheld. Releasing one needs a class override, an impact-assessment note of at least 30 characters that the server stamps with who and when, and a provider whose maximum classes include it. Other personal data leaves as keyed pseudonyms. Data that is not personal is sent as is.

A pseudonym is an HMAC-SHA256 value ([RFC 2104](https://www.rfc-editor.org/rfc/rfc2104)) that is stable for one connection and different on every other one. The record id never leaves either: each row carries a pseudonym, and the instance remembers which record it stands for so that inbound events can be matched. The document is careful to add that pseudonymised data is still personal data under [Article 4 of the GDPR](https://gdpr-info.eu/art-4-gdpr/). That is why personal data goes by default only to a provider whose agreement is recorded.

The wizard shows a **privacy preview**: one real record exactly as it would leave, built without writing a log row, token or pseudonym map. The same idea of masking for AI agents is in [masking personal data from AI agents](/blog/masking-personal-data-from-ai-agents/).

## How do webhooks work in and out?

Incoming webhooks arrive at `POST /hooks/in/{connection}`. Each connection has its own secret. The signature is checked on the raw body in constant time before the body is read as JSON. The timestamp must be within five minutes, and an event id is accepted once, so a replay is refused. The schemes supported are [Standard Webhooks](https://www.standardwebhooks.com), GitHub's `X-Hub-Signature-256` and Stripe's `Stripe-Signature`. A bad signature, a stale timestamp, a missing header and a replay all answer the same `401`. The body is capped at 256 KiB and each connection address is limited to 240 requests a minute. For general background, the [Wikipedia article on webhooks](https://en.wikipedia.org/wiki/Webhook) is a fair start.

What comes in is checked as strictly as what goes out. The inbound gate writes through the normal governed commands as a "connector principal" whose groups cannot exceed the owner's, and an item that names a field outside the allowlist is rejected, not silently trimmed. An action that needs approval, such as posting an invoice, comes back as a proposal. Read [workflows and approvals](/docs/concepts/workflows-and-approvals/) for that loop.

Outgoing webhooks are signed with the same Standard Webhooks scheme and retried with backoff: 5 seconds, 30 seconds, 5 minutes, 30 minutes and 2 hours, with jitter. After the last retry the run is marked `dead_letter`. A retry first checks that the connection is still connected and its basis still active, so withdrawing consent stops queued deliveries.

```bash
OBOP_SECRET_KEY="a-long-random-string-of-at-least-32-characters" \
OBOP_PUBLIC_URL="https://obop.example.com" \
  obop serve
```

Those two environment variables come from the concept page: the secret key seals credentials, and the public URL is used for webhook addresses. The values above are placeholders.

## What stops a connector from reaching your own network?

One outbound HTTP client serves every connector and OAuth. It speaks https only, with plain http allowed for a loopback host when the operator sets a development switch. Names are resolved once per request, and every address is checked against non-public ranges: private, loopback, link-local including the cloud metadata address, and others. That is the defence against server-side request forgery ([OWASP](https://owasp.org/www-community/attacks/Server_Side_Request_Forgery)) and against DNS rebinding. Redirects are never followed. Requests are capped at 1 MiB and responses at 2 MiB.

Credentials are sealed with ChaCha20-Poly1305 ([RFC 8439](https://www.rfc-editor.org/rfc/rfc8439)) under a key derived with HKDF ([RFC 5869](https://www.rfc-editor.org/rfc/rfc5869)) from `OBOP_SECRET_KEY`. They are write-only: a response shows at most the last four characters of a long value. Where a provider needs OAuth, the flow is the authorization code flow with PKCE ([RFC 7636](https://www.rfc-editor.org/rfc/rfc7636)). The design notes that it was tested against a fake provider on loopback, and no real provider is called in any test. Without `OBOP_SECRET_KEY` a random key is kept in the database next to the data, which the compliance checklist flags as acceptable for evaluation only.

## What stays your job?

Quite a lot, and the document says so. You decide the purposes and the legal basis, conclude the agreements with recipients and carry the accountability. The **Processing register** lists each connection with its recipient, purpose, basis, categories of personal data, transfer basis, agreement and retention, and exports as CSV. It is a starting point for your own record of processing, not a replacement. A person can withdraw consent with one button: the connection is revoked and its credentials, tokens and pseudonym maps are removed.

Agents use the same commands through MCP and REST. Connecting, pausing, resuming, retrying and revoking a connection, withdrawing a basis, and any policy that releases more than the default are proposals that a person approves, and credentials never appear in a tool result. See [agent tokens](/blog/obop-agent-tokens-scopes-and-revocation/) and [the MCP guide](/docs/agents/mcp/).

<figure>
<img src="/blog/connectors-webhooks-and-gdpr-data-flows/docs-connectors-concept.png" alt="Real screenshot of the obop documentation page Connectors and compliant data flows, from a local build of the site, with the notice that this supports compliance and does not provide it." width="1200" height="800" style="max-width:100%;height:auto">
<figcaption>Screenshot of the Connectors concept page from a local build of this site.</figcaption>
</figure>

## Is there a video on webhooks?

If webhooks are new to you, this short explainer covers the idea in general terms: [Top 3 Things You Should Know About Webhooks!](https://www.youtube.com/watch?v=x_jjhcDrISk), by ByteByteGo on YouTube. It is not about obop.

## What to read next

- [Self-hosting obop with Docker and PostgreSQL](/blog/self-hosting-obop-docker-postgresql/): where `OBOP_SECRET_KEY` is set.
- [How agents propose and people approve](/blog/how-obop-agents-propose-and-people-approve/).
- [One command, three doors](/blog/one-command-three-doors-cli-rest-mcp/): why every connector action is also a command.
- The [security reference](/docs/reference/security/) and the [Model Context Protocol](https://modelcontextprotocol.io) site.
