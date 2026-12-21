---
title: "Masking personal data from AI agents: how obop does it"
description: "obop shows an AI agent personal data as tokens such as EMAIL_1, withholds sensitive fields and lets it pass tokens back. How it works and what it does not cover."
date: "2026-12-15"
author: "obop"
---

Masking personal data from AI agents is one of the first questions a business should ask before it connects an agent to its records. In obop the server does the masking, not the agent and not the prompt. This post explains what an agent receives instead of a name or an email address, how it can still do useful work, and where the protection stops.

## What does an agent see instead of a person's data?

An agent is any caller that uses an agent token: an MCP client, a script on the REST API or the command line. For each field the server looks at two facts the module declared: the field's data class and whether it is flagged `personal_data`. The [data classes page](/docs/concepts/data-classes-and-masking/) lists seven classes: `none`, `public_directory`, `internal`, `confidential_hr`, `special_category`, `financial` and `secret`.

The rule is short. A person sees values in clear under their normal permissions. An agent sees ordinary data in clear, personal data as a token, and the sensitive classes not at all. The three sensitive classes are `confidential_hr`, `special_category` and `financial`; `secret` is write-only. The rule is written in plain code in the [obop-masking crate](https://github.com/SpaceCorps/obop/tree/main/src/crates/kernel/obop-masking): one function picks allow, mask or deny from the kind of caller, the class and the personal-data flag.

<figure style="margin:1.5rem 0">
<img src="/blog/masking-personal-data-from-ai-agents/diagram-agent-view-of-a-record.png" alt="Diagram, not a screenshot: a stored record with a name, an email, a tax id and a state passes through the server's per-class rules and reaches the agent as NAME_1, EMAIL_1, the state in clear and a denied list naming party.tax_id." width="1100" height="420" loading="lazy" style="max-width:100%;height:auto">
<figcaption>A diagram of the rule, with invented example values. It is not a screenshot.</figcaption>
</figure>

## What does a masked answer look like?

The [masking tokens page](/docs/agents/masking/) shows a real answer shape. Personal fields come back as `EMAIL_4`, `NAME_5` or `NOTES_6`, and the fields that were withheld are named in a `denied` list:

```json
{
  "denied": ["party.tax_id"],
  "value": { "email": "EMAIL_4", "id": "01a14650-2667-...", "name": "NAME_5", "notes": "NOTES_6" }
}
```

The token is built from the field name and a counter. An empty value stays null. A number, a yes/no value or a list in a personal field also gets a token, and it restores to the same typed value later. The same list of `denied` fields appears over REST and over MCP, so the agent can tell the user "I cannot see the tax id" instead of guessing.

## How can an agent work with data it cannot read?

Tokens are stable inside one table. The same value in a field of the same name gets the same token, so an agent can see that two records mention the same email without knowing the email. The same value in a field with another name gets a different token. The counter is shared, so the number in a token says nothing about the record and the docs tell you not to parse it.

The agent can also write with tokens. When a value in a write is exactly a token the agent was shown, the server swaps in the real value before saving. The page's example copies a contact into a new lead:

```bash
curl -s -X POST http://127.0.0.1:8080/api/lead/create \
  -H "Authorization: Bearer $AGENT_TOKEN" -H 'content-type: application/json' \
  -d '{"title":"Support renewal","contact_name":"NAME_5","contact_email":"EMAIL_4"}'
```

A person who opens that lead sees the real name and email. The agent only handled placeholders. That is the idea behind the [mask-and-restore design](https://github.com/SpaceCorps/obop/blob/main/docs/spec/security-privacy.md) in the security spec, and it is why an agent can still draft, triage and link records. For the same idea in a general setting, the Wikipedia article on [tokenization in data security](https://en.wikipedia.org/wiki/Tokenization_%28data_security%29) describes a token that stands in for a value held elsewhere.

<figure style="margin:1.5rem 0">
<img src="/blog/masking-personal-data-from-ai-agents/docs-masking-tokens-page.png" alt="Screenshot of the Masking tokens page of the obop documentation, captured from a local build of the website: the heading, the section What an agent receives and the first JSON example." width="1100" height="800" loading="lazy" style="max-width:100%;height:auto">
<figcaption>The masking tokens page in the docs, captured from a local build of this site. A real page, not a design preview.</figcaption>
</figure>

## What are the rules for tokens?

Four rules from the docs matter in practice.

1. **One table per agent token or session.** A different agent token, or a new MCP session, starts a fresh table, so a token an agent remembers from yesterday may not resolve today.
2. **Tables expire.** A table is forgotten 24 hours after its last change over REST, and 2 hours after the last request of an MCP session over HTTP. A server restart does not lose a table, because the tokens are kept sealed in the database.
3. **A write token must belong to the caller.** A token the server does not know is not refused. It is saved as the literal text, so an agent that reuses an old token should check the record.
4. **Tokens cannot unmask themselves.** A token written into a field that the agent reads in clear is refused with `400`, so an agent cannot write a token into a plain field and read the real value back.

The docs also say the server checks only that the caller holds at least one permission group when it restores a token. It does not check that the caller could still read the record the token came from. That is stated as a limit, and it is a reason to keep agent tokens narrow. The [permission groups page](/docs/concepts/permission-groups/) explains the groups.

## Can an agent search for a hidden value?

No, and this is deliberate. Filters and sorting run on the real values before masking, so if they were allowed, an agent could find a hidden email by guessing and checking. The docs close that door: an agent may only filter and sort on fields it can read in clear. Asking for any other field fails with the same error as a field that does not exist, such as `unknown field party.email`.

## What does masking not do?

The docs are blunt about the limits, and so should we be.

- **It does not read free text.** If a person types a phone number into a note, the note is shown as it is unless the field is flagged as personal data. Classify free-text fields that may hold personal data as personal data.
- **It protects fields, not reasoning.** An agent that is told a real value in chat can repeat it. Keep real personal data out of prompts.
- **It is not a legal guarantee.** Treat it as one layer. The [security reference](/docs/reference/security/) and the [security and privacy spec](https://github.com/SpaceCorps/obop/blob/main/docs/spec/security-privacy.md) describe the other layers, and some of them are planned, not built.
- **Erasure is partial.** Contacts has an `erase` action that anonymises a record in place; other apps do not yet. That action needs a person's approval, see [how agents propose and people approve](/blog/how-obop-agents-propose-and-people-approve/).

The [GDPR text on data protection by design](https://gdpr-info.eu/art-25-gdpr/) names pseudonymisation as one measure, and [Article 5](https://gdpr-info.eu/art-5-gdpr/) sets out data minimisation. Masking helps with that kind of aim. Whether it is enough for your business is a question for your own counsel; nothing here is legal advice.

## What should you tell the agent?

Put the rule in the agent's instructions as well. The docs suggest this wording:

> Personal data is masked. You will see placeholders such as NAME_1 or EMAIL_2. Never try to guess or reconstruct the real value. To use a person's details in a new record, copy the placeholder. If a field is listed as withheld, tell me you cannot see it instead of asking for it.

Then check your own fields. A module cannot be installed unless every field has a description, a data class and a permission group, and a personal-data field may never be class `none`. The reasoning behind that gate is in [the data model post](/blog/obop-data-model-one-shared-model/). Finally, give the agent a token with only the groups it needs; [the token post](/blog/obop-agent-tokens-scopes-and-revocation/) shows how. The [safety page](/docs/agents/safety/) adds a reminder to be careful with `notes` fields, since people type anything in them.

If you want a plain-language comparison of masking, tokenization and encryption in general, here is a third-party video: [Tokenization vs Encryption vs Masking: How Sensitive Data Is Protected](https://www.youtube.com/watch?v=aiOublCiR0E) on the Cyber Security Entertainment channel. It is about the general ideas, not about obop.

<figure style="margin:1.5rem 0">
<img src="/blog/masking-personal-data-from-ai-agents/docs-data-classes-page.png" alt="Screenshot of the Data classes and masking page of the obop documentation, captured from a local build of the website: the heading and the table of the seven data classes." width="1100" height="800" loading="lazy" style="max-width:100%;height:auto">
<figcaption>The data classes page in the docs, captured locally. A real page, not a design preview.</figcaption>
</figure>

## What to read next

Read the [masking tokens page](/docs/agents/masking/) and [data classes and masking](/docs/concepts/data-classes-and-masking/) in full, then the [agents overview](/docs/agents/). The earlier posts on [how agents propose and people approve](/blog/how-obop-agents-propose-and-people-approve/) and [one command through three doors](/blog/one-command-three-doors-cli-rest-mcp/) show where masking sits in the request path. The [roadmap](/roadmap/) lists what is still planned, and all code is in the [obop repository](https://github.com/SpaceCorps/obop).
