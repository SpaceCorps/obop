---
title: "Open-source PDF signing in obop: Sign, Documents and the DocuSeal bridge"
description: "How obop signs a PDF through a one-time link: SHA-256 of the exact file, what is recorded, the limits of a simple electronic signature, and the DocuSeal bridge."
date: "2026-12-22"
author: "obop"
---

PDF signing in obop means that a member of staff sends a PDF from the Documents app, and one other person without an account signs it through a long random link. This post explains the steps, what evidence is kept, what the signature does not prove, and the separate bridge to DocuSeal. The signing feature is marked experimental, and its design document says it is proposed and has not been run on a live instance.

## What do the two apps hold?

Documents is a register of business documents: folders, and records with a kind, an owner, an expiry date, a confidentiality level and a draft, published and archived flow. You can upload the file itself, up to 25 MiB. Confidentiality is enforced: confidential and restricted documents are visible only to their owner and to managers. See the [Documents app page](/apps/documents/) and [documents.toml](https://github.com/SpaceCorps/obop/blob/main/src/packages/documents.toml).

<figure>
<img src="/blog/sign-and-documents-pdf-signing/apps-documents-page.png" alt="Real screenshot of the Documents app page on a local build of the obop site, with its name, maturity and version." width="1200" height="800" style="max-width:100%;height:auto">
<figcaption>Screenshot of the Documents app page, from a local build of this site.</figcaption>
</figure>

Sign holds templates and signature requests with a draft, sent, signed, declined and expired flow. The package is version 0.3.2 and depends on Documents. Its definition is in [sign.toml](https://github.com/SpaceCorps/obop/blob/main/src/packages/sign.toml), and the [Sign app page](/apps/sign/) marks it experimental and says to try it with sample data first.

<figure>
<img src="/blog/sign-and-documents-pdf-signing/apps-sign-page.png" alt="Real screenshot of the Sign app page on a local build of the obop site, showing Experimental, version 0.3.2 and the warning about typed names." width="1200" height="800" style="max-width:100%;height:auto">
<figcaption>Screenshot of the Sign app page, from a local build of this site.</figcaption>
</figure>

## How does signing through a link work?

1. A person with `sign.user` creates a request with a title, the signer's name and the Document.
2. The `send_document` action takes the [SHA-256](https://www.rfc-editor.org/rfc/rfc6234) of the file and keeps an exact copy. Replacing the Document's file later cannot change what was sent; if it is replaced, signing stops and you start a new request. An agent can only propose this step.
3. A person with `sign.manager` creates a signing link. It is shown once, only a hash of it is stored, it works once, and it lasts 14 days by default. obop sends no email, so you hand it over yourself.
4. The signer reads the PDF, types their full name, ticks that they agree and presses Sign. There is no account, no cookie and no script on that page.
5. In one atomic step the request is marked signed with the evidence and an entry is written to the security log. A second submit changes nothing.

Creating a link needs the manager group because whoever holds a link can sign with it. For the same reason an agent token cannot create or revoke one.

<figure>
<img src="/blog/sign-and-documents-pdf-signing/diagram-signing-link-flow.png" alt="Diagram, not a screenshot: a draft request is sent with a SHA-256, a manager creates a one-time link, the signer signs and the evidence is logged." width="1200" height="630" style="max-width:100%;height:auto">
<figcaption>A diagram drawn for this post from docs/SIGN.md.</figcaption>
</figure>

## What is recorded, and what does it prove?

The request keeps the file hash, the time by the server clock, the typed name, the address reported by the proxy chain, the browser and an id for the consent wording. The hash follows the [Secure Hash Standard](https://csrc.nist.gov/pubs/fips/180-4/upd1/final). The security log gets a digest of the evidence, and reading a signed request shows an `evidence_check` of `matches`, `differs` or `no_entry`.

Be clear about the limits, as [SIGN.md](https://github.com/SpaceCorps/obop/blob/main/docs/SIGN.md) is:

- It is a simple electronic signature. It does not show who the person was; the typed name is whatever they typed.
- It is not an advanced or qualified signature under [eIDAS](https://eur-lex.europa.eu/eli/reg/2014/910/oj), and it has no trusted timestamp.
- It is not tamper-proof. An administrator, or anyone who can write the database, can change the record and the log entry together.
- The address is only as good as your proxy. Set `OBOP_TRUST_PROXY=1` behind a proxy that appends the client address to [X-Forwarded-For](https://developer.mozilla.org/en-US/docs/Web/HTTP/Reference/Headers/X-Forwarded-For), and never on an instance reachable without it.
- The consent wording is a draft for counsel, and the translations are machine-drafted.

Whether this is enough for a given contract depends on the law that governs it. Ask a lawyer before you rely on it. The typed name, address and browser are personal data, and there is no automatic erasure for them yet, which matters for requests under [Article 17 of the GDPR](https://gdpr-info.eu/art-17-gdpr/).

## What can you do after several people sign?

One Document can have several requests, one per signer. A manager may tick **Show history** on each, so that signers see the typed names and times of those who already signed the same file, and are told so before they sign. Do not tick it for a file sent to unrelated people, or each will see the others' names.

When every request about a Document is signed, a manager can make a link to a signed copy: the exact file that was signed, followed by an added certificate page listing each signature. The page leaves out addresses and browsers. The link works for 30 days, can be revoked, and anyone who has it can read the copy.

## How do you set it up safely?

Before a real person gets a link, set `OBOP_PUBLIC_URL` to the external address, because the signer's submit is accepted only from the page's own origin. Behind a TLS proxy without it, every attempt would be refused. Then run a throwaway request with a made-up PDF and check the recorded address. Proxy access logs contain the link, so protect them like the link itself. Install the packages with:

```bash
obop modules install-from documents
obop modules install-from sign
```

Take a backup before upgrading an older Sign install; [backups and restore](/blog/backups-restore-and-migrations/) explains how.

## What about DocuSeal?

[DocuSeal](https://www.docuseal.com/) is a separate signing service with [open source code](https://github.com/docusealco/docuseal) under the [AGPL](https://www.gnu.org/licenses/agpl-3.0.en.html). obop talks to it over HTTPS and bundles none of it, so obop's [AGPL-3.0-only licence](https://www.gnu.org/licenses/agpl-3.0.html) is unaffected. The bridge is the `sign_docuseal` package plus a connector: obop creates a submission from a template you prepare in DocuSeal, and DocuSeal's webhook reports back.

The bridge is implemented but experimental, tested against a local stand-in and not against a live DocuSeal server. An event never marks a request as signed; a person still does that, with approval for agents. The webhook check is a shared secret, not a signature over the body, so treat events as hints to confirm in DocuSeal. It does not upload a PDF from Documents or pull the signed file back. The setup steps, including the data-policy change that lets DocuSeal receive the signer's email, are in [SIGN-DOCUSEAL.md](https://github.com/SpaceCorps/obop/blob/main/docs/SIGN-DOCUSEAL.md). How connectors gate outgoing data is in [this post](/blog/connectors-webhooks-and-gdpr-data-flows/).

## How does hashing make this work?

[SHA: Secure Hashing Algorithm](https://www.youtube.com/watch?v=DMtFhACPnTY), by Computerphile on YouTube, explains how a file becomes a short fingerprint that changes when the file changes. That is the property obop uses to tie a signature to exact bytes. It is not an obop video.

## What to read next

- [Masking personal data from AI agents](/blog/masking-personal-data-from-ai-agents/), which covers why an agent sees tokens instead of signer names.
- [Agent tokens, scopes and revocation](/blog/obop-agent-tokens-scopes-and-revocation/).
- [Two-factor sign-in and passkeys](/blog/two-factor-sign-in-and-passkeys/) for the staff who make links.
- [Workflows and approvals](/docs/concepts/workflows-and-approvals/).
- The [roadmap](/roadmap/).
