---
title: "Agent tokens in obop: scopes, one-time display and revocation"
description: "An obop agent token carries permission groups that only narrow its owner's rights, is shown once and can be revoked at once. How to create one and handle a leak."
date: "2026-12-15"
author: "obop"
---

An agent token is how an AI agent signs in to obop, so the way it is created decides how much damage a mistake can do. This post explains what an obop agent token is, how its scopes work, how to create and revoke one, and what the docs say about leaks. Everything below comes from the token and safety pages and from the code; we say plainly where something is limited.

## What is an agent token?

An agent token is a bearer token that belongs to a person and carries a list of permission groups. The [create an agent token page](/docs/agents/tokens/) gives the main facts:

- It belongs to the person who created it, its owner, and acts with a subset of that person's groups.
- It starts with `obop_` and should be treated like a password.
- It is shown once. obop stores only a hash, so a lost token cannot be recovered. You create a new one.
- Only a person can create tokens. An agent cannot mint another token; asking with an agent token answers `400`.
- It does not expire. Its owner can revoke it at any time, and it stops working while the owner's account is disabled and for good when the owner is offboarded.

A bearer token is the general mechanism described in [RFC 6750](https://www.rfc-editor.org/rfc/rfc6750): whoever holds the token can use it. That is why the one-time display and the narrow scope matter. The [OAuth 2.0 framework, RFC 6749](https://www.rfc-editor.org/rfc/rfc6749), is the wider background for scopes, although obop's own agent token is simpler than an OAuth grant.

## How do scopes work?

Scopes are [permission groups](/docs/concepts/permission-groups/): names such as `crm.user` or `invoicing.manager`. A model names the group that may read it, another that may write it, and each field and action can name its own group. A token lists groups, and the server only lets it use what those groups allow.

The key rule is that a token can only narrow what its owner may do. Asking for a group that is not on the owner's account is refused with an error such as `you do not hold invoicing.manager, so you cannot delegate it`. The one exception is an administrator, who holds `platform.admin` and may name any group the instance has. Even then the token carries only the groups named: `*` is not a group and is refused, and there is no token for everything.

<figure style="margin:1.5rem 0">
<img src="/blog/obop-agent-tokens-scopes-and-revocation/diagram-token-narrows-owner-groups.png" alt="Diagram, not a screenshot: a person who holds base.user, crm.user, invoicing.user and invoicing.manager requests a token with the scopes base.user and crm.user, and the resulting agent token can use only those two groups." width="1100" height="420" loading="lazy" style="max-width:100%;height:auto">
<figcaption>A diagram of the narrowing rule. It is not a screenshot.</figcaption>
</figure>

The docs list the common groups of the built-in apps. `base.user` reads and writes Contacts with personal data masked. `crm.user` works leads. `invoicing.user` reads and writes invoices, and `invoicing.manager` lets the agent propose posting an invoice, which a person still approves. Installed packages add groups of their own, for example `helpdesk.agent`. The [apps pages](/apps/) list each app's groups.

## How do you create a token?

There are three ways. In the back office, open Customize, Security and go to Agent tokens: type a label, tick the groups and choose Create agent token. The token is shown once with a Copy button.

Over REST, sign in as a person and ask for a token with a list of scopes and a label of at most 80 characters:

```bash
curl -s -X POST http://127.0.0.1:8080/api/auth/agent-token \
  -H "Authorization: Bearer $SESSION_TOKEN" \
  -H 'content-type: application/json' \
  -d '{"scopes":["base.user","crm.user"],"label":"triage-bot"}'
```

With the command line, on a machine that can reach the database:

```bash
obop agent-token alice --scopes base.user,crm.user --label triage-bot
```

The login that gives the session token lasts 12 hours. If two-factor sign-in is on for the account, the login first answers with an `mfa_required` challenge; see the [two-factor page](/docs/concepts/two-factor-authentication/). The [REST reference](/docs/reference/rest-api/) and the [CLI reference](/docs/reference/cli/) cover the rest. The earlier post on [one command through three doors](/blog/one-command-three-doors-cli-rest-mcp/) shows how all three reach the same commands.

<figure style="margin:1.5rem 0">
<img src="/blog/obop-agent-tokens-scopes-and-revocation/docs-create-agent-token-page.png" alt="Screenshot of the Create an agent token page of the obop documentation, captured from a local build of the website: the heading, the list of what a token is and the start of the section on choosing scopes." width="1100" height="800" loading="lazy" style="max-width:100%;height:auto">
<figcaption>The create an agent token page in the docs, captured from a local build. A real page, not a design preview.</figcaption>
</figure>

## How do you check what a token can do?

Call `GET /api/commands` with the new token. The [safety page](/docs/agents/safety/) tells you to read that list before you use the token, because it names exactly what the token can call. Over MCP the tool list is exactly the commands the scopes allow, and the same token works for the remote MCP server at `/mcp`; there is nothing MCP-specific to create. See [connect over MCP](/docs/agents/mcp/) and the [Model Context Protocol](https://modelcontextprotocol.io/) site for the protocol itself.

An unknown command, a hidden command and a forbidden command all answer `404 not found`, so a caller cannot probe which commands exist. A command that needs approval is not refused; it is proposed, as the post on [agents proposing and people approving](/blog/how-obop-agents-propose-and-people-approve/) explains.

## How do you list and revoke tokens?

The owner sees their own tokens under Customize, Security, Agent tokens, each with a Revoke button, or over REST with `GET /api/auth/agent-tokens`. The list shows each token's id, label, scopes and creation time, never the token itself. It also returns `delegable`, the groups the owner may put on a new token. To revoke, post to the token's id:

```bash
curl -s -X POST http://127.0.0.1:8080/api/auth/agent-tokens/5f0c.../revoke \
  -H "Authorization: Bearer $SESSION_TOKEN"
```

The token stops working at once. Creating and revoking are both written to the security log, without the token. Two limits are worth knowing. The command line cannot list or revoke tokens yet. And an administrator cannot list or revoke one person's tokens one by one; the administrator's tool is to disable or offboard the account, which ends all of that person's tokens.

## What if a token leaks?

The [safety page](/docs/agents/safety/) gives the order. The owner revokes the token. If the owner cannot be reached, an administrator offboards the owning user under Customize, Security, People, or with `obop admin offboard USER`. That disables the account and ends every session, agent token and connected app for good. A plain disable stops the tokens only until the account is enabled again.

Then review what the token did. The docs are honest here: records changed by an agent are not yet marked as such in the interface, so you compare against backups and the approvals you granted. The security log shows when a token was created and revoked, with its label and groups. An audit view of what an agent did is on the [roadmap](/roadmap/), not built. Prevention is cheaper: keep the token in an environment variable or secret store, never in a repository or a prompt, make one token per agent and per task, and give each only the scopes it needs. The principle is old and general; Wikipedia describes the [principle of least privilege](https://en.wikipedia.org/wiki/Principle_of_least_privilege), and obop builds its token rules around it.

<figure style="margin:1.5rem 0">
<img src="/blog/obop-agent-tokens-scopes-and-revocation/docs-safety-best-practices-page.png" alt="Screenshot of the Safety best practices page of the obop documentation, captured from a local build of the website: the heading, the advice to give the least that works and the start of the section on one token per agent." width="1100" height="800" loading="lazy" style="max-width:100%;height:auto">
<figcaption>The safety best practices page in the docs, captured locally. A real page, not a design preview.</figcaption>
</figure>

## What limits does the design have?

- Tokens do not expire. Revocation is the only way to end one apart from disabling the account.
- Row rules exist only in some apps. CRM has none, so an agent with `crm.user` can read every lead.
- Personal data is masked and sensitive classes are withheld, but only for fields that are classified; see [masking personal data from AI agents](/blog/masking-personal-data-from-ai-agents/).
- Failed sign-ins are rate limited, and so are requests on `/mcp` per token. Other REST calls have no per-token limit; the [environment variables](/docs/reference/environment/) list the settings.
- The browser sign-in (OAuth) for MCP clients gives a one-hour token that works on `/mcp` only. The docs say it has not yet been tried with Claude Desktop, claude.ai or Claude Code.

The wider security design is in [docs/spec/security-privacy.md](https://github.com/SpaceCorps/obop/blob/main/docs/spec/security-privacy.md), and the sign-in code lives in the [obop-auth crate](https://github.com/SpaceCorps/obop/tree/main/src/crates/kernel/obop-auth). If you want a general video on how OAuth tokens and scopes work, here is a third-party one: [OAuth 2.0 - Simply Explained](https://www.youtube.com/watch?v=my_BY8lIi3Q) by the m365 Show channel. It is about OAuth in general, not about obop.

## What to read next

Read [create an agent token](/docs/agents/tokens/) and [safety best practices](/docs/agents/safety/) in full, then [permission groups](/docs/concepts/permission-groups/). To see what the token gets back from the server, read [the post on masking](/blog/masking-personal-data-from-ai-agents/). The code and issues are in the [obop repository](https://github.com/SpaceCorps/obop).
