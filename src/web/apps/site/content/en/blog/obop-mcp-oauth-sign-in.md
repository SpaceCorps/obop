---
title: "MCP OAuth sign-in in obop: connect a chat client without pasting a token"
description: "How obop's MCP OAuth sign-in works: PKCE, the consent page, permission groups, expiry, token rotation, revoking access and what is still untested."
screenshot: "/blog/obop-mcp-oauth-sign-in/consent.png"
date: "2027-01-01"
author: "obop"
---

MCP OAuth sign-in lets a chat client connect to your obop instance through a browser page, without you pasting a token into it. This post walks through the flow, what you agree to on the consent page, how long access lasts, how to end it and what has not been tried yet.

## Why a browser sign-in for MCP?

The [Model Context Protocol](https://modelcontextprotocol.io/) is how AI clients call tools. Every obop instance serves it at `/mcp`. A script or a developer tool can send an [agent token](/docs/agents/tokens/) as a bearer header. Many chat apps instead expect the user to add a custom connector by address and sign in, as the [MCP authorization specification](https://modelcontextprotocol.io/specification/2025-11-25/basic/authorization) describes.

So each obop instance is its own authorization server for its `/mcp` endpoint. There is no third-party identity service in the middle, and nothing to switch on. The decision is recorded as D64 in the [decision register](https://github.com/SpaceCorps/obop/blob/main/docs/DECISIONS.md), and the code is in the [obop-oauth crate](https://github.com/SpaceCorps/obop/tree/main/src/crates/kernel/obop-oauth).

## How does the flow work?

<figure>
<img src="/blog/obop-mcp-oauth-sign-in/flow.png" alt="Diagram, not a screenshot: the client reads discovery documents, registers, opens the sign-in and consent page, swaps a code for tokens and then calls /mcp." width="1200" height="560" style="max-width:100%;height:auto">
<figcaption>Diagram of the sign-in from first request to first tool call.</figcaption>
</figure>

1. The client calls `/mcp` without a token and gets `401` with a pointer to the [protected resource metadata](https://www.rfc-editor.org/rfc/rfc9728).
2. It reads the [authorization server metadata](https://www.rfc-editor.org/rfc/rfc8414) to find the endpoints.
3. It registers itself, using [dynamic client registration](https://www.rfc-editor.org/rfc/rfc7591). Clients are public, with no secret.
4. It opens your instance's sign-in page in the browser.
5. After you allow access, it swaps a short-lived code for tokens.

The code flow requires [PKCE](https://www.rfc-editor.org/rfc/rfc7636) with the S256 method, so a stolen code is useless without the client's secret value. The client also names the [resource](https://www.rfc-editor.org/rfc/rfc8707) it wants, which must be the `/mcp` address of your instance. If OAuth is new to you, OktaDev's talk [OAuth 2.0 and OpenID Connect (in plain English)](https://www.youtube.com/watch?v=996OiexHze0) is a good start.

You can look at the metadata of your own instance:

```bash
curl -s https://YOUR-INSTANCE/.well-known/oauth-authorization-server
```

## What do you agree to on the consent page?

First you sign in with your obop account, including your two-factor code or [passkey](/blog/two-factor-sign-in-and-passkeys/) if the account uses one. An account that still has to enrol a second factor or change a temporary password is sent to the back office first.

Then the consent page names the application and the address the browser will return to. You tick the permission groups to hand over and pick how long the access lasts: 1, 7, 30 or 90 days. Then you press Allow, or refuse. Your groups start ticked, except the administrative ones, so untick what the app does not need.

<figure>
<img src="/blog/obop-mcp-oauth-sign-in/consent.png" alt="Real screenshot of the obop consent page on a local build: a sample client, its return address, and permission group boxes." width="1200" height="750" style="max-width:100%;height:auto">
<figcaption>Screenshot of the consent page with a made-up sample client.</figcaption>
</figure>

The app can only narrow you. You are offered only groups you already hold. Its actions are recorded as those of your agent, and steps that need approval still wait for a person. The client cannot approve its own proposal. See [how agents propose and people approve](/blog/how-obop-agents-propose-and-people-approve/). Personal data is [masked for agents](/blog/masking-personal-data-from-ai-agents/) here as elsewhere.

## How long does a token live?

The access token lasts one hour. It is a scoped agent token bound to `/mcp`, so it is refused on the REST API. A refresh token gets the next one, and it can be used once: each refresh replaces it. If a used refresh token or a used code shows up again, obop ends the whole connection and writes it to the security log. The [OAuth security best practice](https://www.rfc-editor.org/rfc/rfc9700) recommends this kind of rotation for public clients.

## How do you see and end connections?

Every person finds their own connections under Customize, Security, Connected apps, with groups and end date. Revoke ends one at once. Disabling an account stops its apps. A password change does not, so revoke them in the list if you suspect trouble. The [token post](/blog/obop-agent-tokens-scopes-and-revocation/) covers the same ideas for pasted tokens.

<figure>
<img src="/blog/obop-mcp-oauth-sign-in/connected-apps.png" alt="Real screenshot of the Connected apps list in the back office of a local build, with two sample connections, their groups, end dates and revoke buttons." width="1200" height="750" style="max-width:100%;height:auto">
<figcaption>Screenshot of two sample connections on a local instance.</figcaption>
</figure>

## What about sign-in on a phone, or with Microsoft?

Native mobile apps use the same authorization server, but they are treated differently. A client that registers as a mobile app gets a token for the REST API that is the person themselves, narrowed to the groups handed over. The approval gates that hold an AI agent, and the masking of personal fields, do not apply to it. Each sign-in is a device that the person can see and revoke. Do not register an AI tool that way.

If "Sign in with Microsoft" is switched on, the connection's sign-in page also shows that link. The repository says this path was built against a stand-in only and not against a real Microsoft tenant.

## What is written to the security log?

Allowing and refusing a connection, revoking it and a reused code or refresh token are all logged, as `oauth_authorize`, `oauth_denied`, `oauth_revoked` and the reuse events. Codes and refresh tokens are stored as SHA-256 hashes, not in clear text. Connections and refresh records are part of `obop backup`; the short-lived codes and sign-in flows are not.

## What does an operator need to set up?

Set `OBOP_PUBLIC_URL` to the external address when a proxy is in front. The issuer, the endpoints and the token binding come from it. Forward `/mcp`, `/oauth/*` and the `/.well-known/` paths. The [deployment guide](https://github.com/SpaceCorps/obop/blob/main/docs/DEPLOY.md) has the list. A hosted client such as claude.ai connects from its provider's servers, so the instance must be reachable over HTTPS from the internet.

Registration is open, because MCP clients expect it. It is limited per address and in total, and the consent page says obop cannot verify who runs an application. You can restrict where codes may be sent with `OBOP_OAUTH_MCP_REDIRECT_HOSTS`, for example `claude.ai,localhost`. That is not proof of who the client is. It only stops a code from going anywhere else. Client ID metadata documents are supported but off by default, behind `OBOP_OAUTH_CIMD_HOSTS`.

## What has not been tested?

This is the most important caveat. The [MCP documentation](/docs/agents/mcp/) says obop built the sign-in against the specifications and tested it with its own client in automated tests, and that the real Claude apps have **not yet been connected** to it. How those apps register, which redirect addresses they send and how they handle a refusal are taken from the specifications.

Also note that obop serves the protocol revisions from 2025-03-26 to 2025-11-25. The newer 2026-07-28 revision is not implemented. A client that supports both should fall back.

If a client fails to connect, you still have a second route. Create an agent token and pass it as a header, as the [REST and MCP docs](/docs/agents/) show. Then check the security log, and the [troubleshooting page](/docs/agents/troubleshooting/).

A sensible first try is a separate account with few groups, sample data and a one day lifetime.

## What to read next

- [Connect over MCP, client by client](/docs/agents/mcp/)
- [Safety rules for agents](/docs/agents/safety/)
- [Instance branding, including the consent page](/blog/obop-instance-branding/)
- [One command, three doors](/blog/one-command-three-doors-cli-rest-mcp/)
- [The repository on GitHub](https://github.com/SpaceCorps/obop)
