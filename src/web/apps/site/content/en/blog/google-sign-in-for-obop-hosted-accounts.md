---
title: "Sign in with Google for obop hosted accounts: what is built"
description: "How obop's Sign in with Google works for hosted control plane accounts, what an operator must set up, the account rules, and why it is not live yet."
date: "2026-12-24"
author: "obop"
---

Sign in with Google is built for the obop control plane, the app where people sign up and own hosted instances. It has been tested against stand-ins only and has never run against Google. This post explains the round trip, the account rules, the setup an operator needs and what is still missing.

On 24 December 2026 the public plans reply of obop.dev said `google: false`, so the button is not switched on there.

## What does Sign in with Google cover in obop?

It covers the account of the person who owns instances. It does not cover the users inside an instance. An instance still has its own administrator and password, as [the hosting and pricing post](/blog/obop-pricing-and-hosting/) describes. Sign-in with Microsoft for instance users is a different feature.

A control plane that has a Google OAuth client shows **Continue with Google** above the email and password boxes at `/app/`. It works for a new account and for an account that was made with Google before. The background is in [DEPLOY.md](https://github.com/SpaceCorps/obop/blob/main/docs/DEPLOY.md), in the section on Continue with Google.

<figure>
<img src="/blog/google-sign-in-for-obop-hosted-accounts/signup-with-google.png" alt="Real screenshot of the obop sign-up app running locally with a made-up Google client: a Continue with Google button above email and password boxes." width="1200" height="750" style="max-width:100%;height:auto">
<figcaption>Screenshot of a local control plane. The client id is invented and points at no Google project.</figcaption>
</figure>

## How does the round trip work?

It is the authorization code flow with [PKCE](https://datatracker.ietf.org/doc/html/rfc7636) and a nonce, on top of [OAuth 2.0](https://datatracker.ietf.org/doc/html/rfc6749) and [OpenID Connect](https://openid.net/specs/openid-connect-core-1_0.html). The handlers are in [platform_google.rs](https://github.com/SpaceCorps/obop/blob/main/src/crates/kernel/obop-http/src/platform_google.rs) and the decisions are in [google.rs](https://github.com/SpaceCorps/obop/blob/main/src/crates/kernel/obop-platform/src/google.rs).

The first route, `GET /api/platform/google/start`, sends the browser to Google and sets a cookie with a random value. The control plane keeps only a hash of that value, with the nonce and the PKCE verifier, for ten minutes and for one use.

The second route is the callback. It takes the stored row once, checks the cookie, trades the code for an ID token on the server and checks the token: the RS256 signature against Google's published keys, the issuer, the audience, the nonce, the expiry and that the email is verified. The access token is never read or kept.

The third route spends a one-time code that lasts 60 seconds, together with the cookie. The reply is the same as for a password sign-in: a session, or a request for a second factor. A session never travels in an address.

<figure>
<img src="/blog/google-sign-in-for-obop-hosted-accounts/diagram-round-trip.png" alt="Diagram, not a screenshot: the four steps of the sign-in, from start to Google to callback to the exchange of a one-time code." width="1200" height="630" style="max-width:100%;height:auto">
<figcaption>Diagram of the round trip.</figcaption>
</figure>

To learn the protocol itself, watch [OAuth 2.0 and OpenID Connect (in plain English) by OktaDev](https://www.youtube.com/watch?v=996OiexHze0). Google's own guide is [OpenID Connect for sign-in](https://developers.google.com/identity/openid-connect/openid-connect).

## What data does obop ask Google for?

Only `openid email`. That gives an identifier called `sub` and the address. No name, picture or contacts are requested, and no refresh token.

The identity is the `sub`, not the address. If the address of a Google account changes, the person still gets the same control plane account. The control plane's security log records account creation, sign-ins and refusals. The first two name the account by its email address. The lines are removed after twelve months by default. That is personal data, so put it in your privacy notice; the site has its own [privacy page](/privacy/) and [terms](/terms/).

## Can Google take over an existing account?

No. An identity is never bound to an account that already exists. If someone registered an address with a password, a person who continues with Google for that address is told to sign in with the password. If another Google account made the account, they are told to continue with that one.

The reason is stated in the code: linking by address alone would let a mistaken or malicious provider claim accounts that hold other people's instances. The cost is listed in [ISSUES.md](https://github.com/SpaceCorps/obop/blob/main/docs/ISSUES.md) as AA18. No email address is confirmed on password sign-up, so someone who registers an address first keeps it.

<figure>
<img src="/blog/google-sign-in-for-obop-hosted-accounts/account-exists.png" alt="Real screenshot of the local sign-up app showing the message that an account with this email address already exists and to use its password." width="1200" height="750" style="max-width:100%;height:auto">
<figcaption>Screenshot of the refusal text, reached by opening the app with the error word in the address.</figcaption>
</figure>

## How do you set it up?

You need three settings on the control plane: `OBOP_GOOGLE_CLIENT_ID`, `OBOP_GOOGLE_CLIENT_SECRET` and `OBOP_PUBLIC_URL`. The redirect address is built from the public URL. For obop.dev it would be:

```text
https://obop.dev/api/platform/google/callback
```

In the Google Cloud console, the deploy guide says to make a new project only for this, add the `openid` and email scopes, create a client of type Web application and add that exact redirect address. It warns not to reuse the project of a [Google Drive connection](https://github.com/SpaceCorps/obop/blob/main/docs/GOOGLE-DRIVE-SETUP.md), because that project's scopes would fall under Google's verification. The page names in the guide were not checked by signing in to Google.

With neither client setting present, the feature is off. With only one, or a wrong value, it stays off, the server still starts and prints a warning. At start it also prints the redirect address it will use, so you can compare it with what you gave Google. See the [environment reference](/docs/reference/environment/) and the [self-hosting reference](/docs/reference/self-hosting/) for the other settings.

One more point from the guide: Google removes a client that has had no sign-in and no change for six months. People with Google-only accounts could then not sign in.

## What does a person see when sign-in fails?

The browser is always sent back to the sign-up app. The result sits in the fragment of the address, after the `#`, which a browser does not send to a server or put in a `Referer` header. A failure carries one fixed word and never any text from Google.

The words are `cancelled`, `unavailable`, `failed`, `exists`, `another`, `limited`, `address` and `unverified`. Each has its own sentence in the app. `cancelled` means the person said no at Google. `unverified` means Google has not confirmed the address. `limited` means too many sign-ups came from one address. An operator sees more in the server output: the status and the OAuth error word of a refused token call. `invalid_client` points to a wrong id or secret, and `invalid_grant` to a code that was old or already used.

Someone who made an account with Google and then creates an instance is asked for an instance password of at least 12 characters, twice. It is hashed at once with Argon2id, held only until the instance is set up, and then cleared. An account that already has a password is not asked. If you later turn Google sign-in off by removing the two client settings, accounts made with Google keep their instances, but their owners cannot sign in until it is on again or an administrator sets a temporary password.

## What are the limits today?

The list is short and worth reading before you rely on it.

- It never ran against Google. The first real sign-in is the test. The tests use a stand-in, including [a browser test](https://github.com/SpaceCorps/obop/blob/main/src/web/packages/e2e/tests/google.spec.ts).
- A Google-only account has no password and no two-factor of its own. Use the 2-Step Verification of the Google account. For two-factor on password accounts, see [two-factor and passkeys](/blog/two-factor-sign-in-and-passkeys/).
- Addresses with a `+` and some other characters are refused.
- Instances have no Google sign-in. A person who made a trial this way chooses a password for the instance.
- The button and messages were machine-translated into several languages, and the sign-up app was not tried with a screen reader.
- Sign-up limits per client address apply to new Google accounts too. There is also a cap of eight calls to Google in flight at once, each at most six seconds.

## What to read next

- [What obop is, and is not yet](/blog/what-obop-is-and-is-not-yet/)
- [Hosting and pricing plans](/blog/obop-pricing-and-hosting/)
- [Two-factor sign-in and passkeys](/blog/two-factor-sign-in-and-passkeys/)
- [Getting started](/docs/getting-started/) and the [roadmap](/roadmap/)
- The source on [GitHub](https://github.com/SpaceCorps/obop)
