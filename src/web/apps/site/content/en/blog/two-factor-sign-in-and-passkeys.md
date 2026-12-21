---
title: "Two-factor sign-in and passkeys in obop: what is required, what is tried"
description: "How two-factor sign-in works in obop: authenticator codes, passkeys, recovery codes, the default rule for administrators, the break-glass reset and the limits."
date: "2026-12-21"
author: "obop"
---

Two-factor sign-in in obop means a second step after the password: a six-digit code from an authenticator app, or a passkey. This post explains how to turn it on, which rule applies to administrators by default, what happens when you lose your phone, and which parts have only been tried with software. The facts come from the two-factor documentation page, the security reference and the `obop-auth` crate.

## How does the authenticator code work?

obop uses the time-based one-time password standard, TOTP ([RFC 6238](https://www.rfc-editor.org/rfc/rfc6238), built on [RFC 4226](https://www.rfc-editor.org/rfc/rfc4226)). Any authenticator app works: six digits, a new code every 30 seconds. To set it up, open the account menu, choose **Security** and select **Set up two-factor**. You scan a QR code, or type the key under it. The code is drawn in your browser, and nothing goes to an image service. Nothing becomes active until you enter a correct code. Then you save **10 recovery codes**, which are shown once.

The full walk-through is on the [two-factor authentication page](/docs/concepts/two-factor-authentication/). SMS codes are deliberately not offered.

<figure>
<img src="/blog/two-factor-sign-in-and-passkeys/docs-two-factor-page.png" alt="Real screenshot of the obop documentation page on two-factor authentication, from a local build of the site." width="1200" height="800" style="max-width:100%;height:auto">
<figcaption>Screenshot of the two-factor page of the documentation, from a local build of this site.</figcaption>
</figure>

## What is a passkey, and how does obop use it?

A passkey is a credential made with the [WebAuthn standard](https://www.w3.org/TR/webauthn-3/): your phone, laptop or security key proves that you hold it, bound to the address of your instance, so it cannot be typed into a fake page. The [Computerphile video](https://www.youtube.com/watch?v=xYfiOnufBSk) listed below explains the idea. In obop you open **Security**, find **Passkeys** and choose **Add a passkey**. obop asks for your password again, and a second factor if you already have one.

A passkey can play two roles:

- **A second step.** After the password, sign-in offers **Use a passkey** next to the six-digit code. It satisfies the administrator policy, alone or beside an authenticator app.
- **Instead of the password (optional).** If you turn on **Let me sign in with a passkey alone**, the sign-in page needs no username and no password. It works only with a passkey that verified you (PIN, fingerprint or face) when it was made and again at sign-in. It is off until you switch it on.

The server stores the public key, the credential id, a name, a signature counter and a few flags and dates, never anything that could sign in. A counter that goes backwards, which suggests a copied passkey, is refused and logged. Passkeys need an address: a host name over https, or `localhost` while developing, with `OBOP_PUBLIC_URL` set behind a proxy. An IP address or plain http does not work, and if the address changes, old passkeys stop working. See the [environment reference](/docs/reference/environment/).

## Who has to use it?

By default every person who holds the `platform.admin` group must use two-factor on a new instance whose server has a secret key, `OBOP_SECRET_KEY`. Without the key the policy is not applied. The first administrator of an instance created by a control plane signs in with the password they signed up with and goes straight to setup. Until it is done, every other request answers `403` with the code `mfa_enrolment_required`, and the app shows only the setup.

An administrator can change the policy under Customize, Security: **Require 2FA for admins** (on by default) and **Require 2FA for everyone** (off by default). The settings are stored as `security.require_mfa_for_admins` and `security.require_mfa_for_all`, and apply at the next sign-in. Operators who run tests or a demo can change the default with `OBOP_REQUIRE_MFA_FOR_ADMINS=0`. Permission groups are explained in [permission groups](/docs/concepts/permission-groups/).

<figure>
<img src="/blog/two-factor-sign-in-and-passkeys/diagram-sign-in-steps.png" alt="Diagram, not a screenshot: a password login answers mfa_required with a five minute token, then a code, passkey or recovery code gives a session, and every step is written to the security log." width="1200" height="630" style="max-width:100%;height:auto">
<figcaption>A diagram drawn for this post from the REST section of the two-factor page.</figcaption>
</figure>

## What does the API do?

`POST /api/auth/login` with a password and two-factor on answers `{"mfa_required": true, "mfa_token": "...", "methods": ["totp", "passkey"]}` instead of a session. The token is valid for 5 minutes, allows 5 wrong answers and is not a bearer token. You then send the token with a code, or a recovery code, to `POST /api/auth/login/mfa`, and get a session token back. Wrong codes count toward the same lockout as wrong passwords. Passkeys have their own options and login routes, and the management routes need your password and a recent second factor. The wider interface is in the [REST API post](/blog/obop-rest-api-and-openapi/).

Agent tokens are not people. They do not use two-factor and are not asked for a code, and they cannot set it up, turn it off or reset it for anyone: those routes answer `404` to an agent token. See [agent tokens, scopes and revocation](/blog/obop-agent-tokens-scopes-and-revocation/).

## What if I lose my phone?

Use a recovery code, each of which works once. Or ask an administrator to reset your two-factor from the person's row under Customize, Security, People. The person is signed out and sets it up again. An administrator cannot reset their own that way. The reset is refused while it would leave fewer than two administrators who sign in with a password and a second factor, and any account signs in with Microsoft only.

If no administrator can sign in, the operator who has access to the database runs the break-glass command:

```bash
obop admin reset-mfa alice --db sqlite://obop.db
```

Both routes remove passkeys as well as the authenticator app, and both are written to the security log.

## How are secrets and events handled?

The authenticator secret is stored encrypted with ChaCha20-Poly1305 ([RFC 8439](https://www.rfc-editor.org/rfc/rfc8439)) under a key derived from `OBOP_SECRET_KEY`. Recovery codes are stored as hashes, and a code is accepted once, so a seen code cannot be replayed. Passwords use Argon2id ([RFC 9106](https://www.rfc-editor.org/rfc/rfc9106)). The key can be rotated without downtime with `obop secrets rotate`, described in the [self-hosting reference](/docs/reference/self-hosting/).

Every setup step, wrong code, passkey change, recovery-code use, reset and lockout goes into an append-only log that only administrators can read. It holds who and what and when, and never a code or a key. It is the `security_event` model, so administrators can also read it over REST and MCP, and nobody can write to it through any surface. The code lives in [obop-auth](https://github.com/SpaceCorps/obop/tree/main/src/crates/kernel/obop-auth), including [mfa.rs](https://github.com/SpaceCorps/obop/blob/main/src/crates/kernel/obop-auth/src/mfa.rs) and [passkey.rs](https://github.com/SpaceCorps/obop/blob/main/src/crates/kernel/obop-auth/src/passkey.rs).

<figure>
<img src="/blog/two-factor-sign-in-and-passkeys/docs-security-reference.png" alt="Real screenshot of the obop security reference page of the documentation, from a local build of the site." width="1200" height="800" style="max-width:100%;height:auto">
<figcaption>Screenshot of the security reference from a local build of this site.</figcaption>
</figure>

## What are the limits?

The documents list them plainly:

- TOTP can be phished by a site that relays the code in real time. Passkeys resist that, so prefer them where your devices allow.
- Passkeys were tested with software authenticators written in Rust and with Chrome's virtual authenticator, not with real phones, security keys, Safari or Firefox. They work on instances, not on the sign-up service of a control plane. There is no attestation, so obop cannot tell makes of authenticator apart.
- Whoever controls both the running server and `OBOP_SECRET_KEY` can read the secrets.
- There is no step-up check for sensitive actions and no "remember this browser".
- Single sign-on exists only with Microsoft Entra, has not been tried against a real tenant, and is off until an administrator sets it up.

The broader view is in the [security reference](/docs/reference/security/) and the [security and privacy specification](https://github.com/SpaceCorps/obop/blob/main/docs/spec/security-privacy.md).

## Where can I learn more about passkeys?

[How Passkeys Work - Computerphile](https://www.youtube.com/watch?v=xYfiOnufBSk), by Computerphile on YouTube, explains the idea in general terms. It is not an obop video.

## What to read next

- [Masking personal data from AI agents](/blog/masking-personal-data-from-ai-agents/).
- [Self-hosting obop with Docker and PostgreSQL](/blog/self-hosting-obop-docker-postgresql/).
- [Connectors and webhooks](/blog/connectors-webhooks-and-gdpr-data-flows/): the other side of the secret key.
- [Backups, restore and migrations](/blog/backups-restore-and-migrations/).
