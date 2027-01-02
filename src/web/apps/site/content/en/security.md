---
title: "Security"
description: "Security at obop: how to report a vulnerability, what we do with a report, and a summary of the protections that exist today and the gaps that remain."
lead: "How to report a problem, and what protects your data today."
eyebrow: "Trust"
---

## Report a vulnerability

Please report security problems privately, not in public issues or the forum.

1. Open a **private security advisory** on GitHub: [github.com/SpaceCorps/obop/security/advisories/new](https://github.com/SpaceCorps/obop/security/advisories/new).
2. Describe what you found, how to reproduce it, and what you think the impact is. Do not include real personal data.
3. Give us reasonable time to fix it before you publish.

The same contact is in [`/.well-known/security.txt`](/.well-known/security.txt).

### What to expect

obop is a young project run by a small team, so we cannot promise a response time yet. Our intent is to acknowledge a report, work with you on a fix, credit you if you want, and publish an advisory when a fix is out. There is no bug bounty.

### Please do

- Test only against your own instance or a local build.
- Stop and report if you reach data that is not yours.

### Please do not

- Run denial-of-service tests against this website.
- Access, change or delete other people's data.
- Use social engineering or physical attacks.

## What protects you today

- Passwords are stored with Argon2id; session and agent tokens are stored only as hashes.
- Every field has a data class; agents get masked personal data and no sensitive classes.
- Agents act with scoped tokens; when an agent calls a command marked as needing approval, such as every delete, the call is only proposed, and it runs only if a person approves it.
- One dispatcher serves REST, MCP and `obop call`, so none of them skips permissions or masking; public pages, sign-in routes, file routes and operator commands do not go through it.
- Each instance has its own database; one that a control plane creates on PostgreSQL also gets its own database role.

## What is missing

Change history shows who changed which fields and when. It excludes ordinary reads. You need current read access to the record and each field. Only stored, non-personal choice, yes/no and integer fields with class `none` can show old and new values. For other fields, history keeps only the name. Agents never see values in history. There is no way for an administrator to revoke a single agent token of another person (each person revokes their own under Customize, Security, Agent tokens, and an app connected through the browser sign-in under Connected apps there; offboarding a user ends their tokens), no certification and no independent penetration test yet. Single sign-on exists only for Microsoft Entra and has not been tried against a real Microsoft tenant. A security log of events such as account, sign-in, security-setting and module events exists. The [Security and privacy reference](/docs/reference/security/) lists these in full.

## Supply chain

The repository pins its JavaScript dependencies in a single lockfile and its Rust dependencies in `Cargo.lock`. Releases are not signed. The container image that CI publishes from the `main` and `deploy` branches carries a build provenance record and an SBOM; the workflow does not sign them, and the SBOM lists operating-system packages only, not the Rust or JavaScript dependencies.
