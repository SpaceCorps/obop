---
title: "Email marketing in obop: lists, consent and campaigns that do not send"
description: "Email marketing records in obop: lists, consent status, campaigns and approval. It sends no email yet, so here is what it is good for and what it is not."
date: "2026-12-30"
author: "obop"
---

Email marketing software usually sends the mail. The obop Email Marketing package does not. It keeps your mailing lists, the consent of each contact and your campaigns, and it records when a campaign was sent. This post shows what that is worth, how consent and approval work, and what you still need another tool for.

## What does the package record?

The package is [email_marketing.toml](https://github.com/SpaceCorps/obop/blob/main/src/packages/email_marketing.toml), version 0.4.0, marked beta. It has three models: mailing lists, contacts on a list, and campaigns. It builds on the base package, so a list entry can point to a [contact record](/blog/contacts-and-products-base/) and copy in the name and address. The [app page](/apps/email-marketing/) has the short description.

```bash
obop modules install-from email_marketing
```

A list has a name, a description and a flag saying whether visitors can subscribe themselves. That flag is stored, but the package gives you no sign-up form for it. The website package has a [contact form](/blog/obop-website-package/), which is a different thing: it does not add anyone to a list.

<figure>
<img src="/blog/email-marketing-in-obop/lists.png" alt="Real screenshot of the mailing list overview on a local build with sample data: a newsletter list and a course alumni list." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of two invented lists.</figcaption>
</figure>

## How is consent tracked?

Each contact has a consent status: pending, opted in, opted out or bounced. A new contact starts as pending. There is also a consent date and a consent source, such as a sign-up sheet. A quick filter called "May be mailed" shows only contacts that are opted in.

<figure>
<img src="/blog/email-marketing-in-obop/contacts.png" alt="Real screenshot of the contact list on a local build with sample data: opted in, pending, opted out and bounced contacts." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of invented contacts. The same address can be on two lists, once on each.</figcaption>
</figure>

The server refuses an address that is not an email address, and the same address twice on one list. In a local test, adding an address a second time was refused with a message saying it was already used on that list. The same address on a different list was accepted.

The status is only as good as what you type. obop does not collect consent, send a confirmation message or process an unsubscribe link. Consent for email has legal conditions. The GDPR sets them out in [Article 7](https://gdpr-info.eu/art-7-gdpr/) and the definition in [Article 4](https://gdpr-info.eu/art-4-gdpr/), and national e-privacy rules apply too. The video [GDPR Compliance for Email Marketing Explained](https://www.youtube.com/watch?v=l2LqzAFEcn0) by Omnisend on YouTube is a general introduction from a company that sells its own tool. It is not legal advice and not about obop.

In practice, write down the source at the moment you add someone. "Sign-up sheet at the spring course" is useful a year later. "Old list" is not. If you cannot say where an address came from, leave it pending and do not mail it. A person who is on two lists has two entries, each with its own status, so an opt-out on one does not change the other. When someone asks to stop all mail, search for the address and update every entry. When someone asks to be erased, remember that the address may also be on a contact record elsewhere in obop.

## How does a campaign move from draft to sent?

A campaign has a name, a subject, preview text, a sender, a list, a body and a day. It goes from draft to scheduled, then sent or cancelled. Scheduling needs a day, a sender address and content, and the server refuses it otherwise.

<figure>
<img src="/blog/email-marketing-in-obop/campaigns.png" alt="Real screenshot of the campaign board on a local build with sample data: one draft, one scheduled and one sent campaign." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of the board. The button reads Mark as sent, not Send.</figcaption>
</figure>

Nothing happens on the scheduled day. No job sends the campaign and no job marks it. A person presses Mark as sent after sending it elsewhere. A sent or cancelled campaign is then locked, except for its result numbers.

You enter those numbers yourself or import them: sent, delivered, opened, clicked, bounced and unsubscribed. The server refuses a negative number and any count higher than the number sent. It computes no rates and tracks no opens.

A sensible habit is to keep the body in obop even though another tool sends it. You then have one place that shows what was written, for which list and on which day. The campaign list also has a calendar view of the planned days, which helps you avoid sending two messages in one week. The calendar is a view of the dates you typed. It does not remind you and it does not act.

## Who can mark a campaign as sent?

Marking a campaign as sent needs the manager group and an approval. An assistant that calls it gets a plan, and nothing changes until a person approves. In a local test, an [agent token](/docs/agents/tokens/) asked to mark the spring campaign as sent, and it appeared on the Approvals page beside a request to publish a web page.

<figure>
<img src="/blog/email-marketing-in-obop/approvals.png" alt="Real screenshot of the Approvals page on a local build: two requests from an agent waiting, one to publish a page and one to mark a campaign as sent." width="1920" height="1200" style="max-width:100%;height:auto">
<figcaption>Screenshot of two waiting requests made by a test agent.</figcaption>
</figure>

Scheduling and cancelling do not need approval. The rules are explained in [the approval loop](/docs/agents/approvals/) and in our post on [how agents propose and people approve](/blog/how-obop-agents-propose-and-people-approve/).

## What can an assistant see?

Contacts are personal data. A test agent reading the contact list got stand-in tokens for the name, the address, the consent status, the consent date and the consent source. It could not read who had opted in. That protects the data, but it means an assistant cannot tell you in clear words who may be mailed. A person should check the "May be mailed" filter. Read [masking personal data](/docs/agents/masking/) for how tokens behave.

The same commands work over [REST](/docs/reference/rest-api/), over [MCP](/docs/agents/mcp/) and from the CLI. To add a contact:

```bash
curl -s -X POST http://127.0.0.1:8080/api/email_marketing_contact/create \
  -H "Authorization: Bearer $TOKEN" -H 'content-type: application/json' \
  -d '{"list_id":"<list id>","email":"ada@example.com",
       "consent_status":"pending"}'
```

## Why does it not send email?

obop has a [mail module](https://github.com/SpaceCorps/obop/blob/main/docs/spec/mail.md) for outbound messages, with servers, templates and a delivery log. The email marketing package is not connected to it, and the mail specification lists opt-out suppression and the `List-Unsubscribe` header as not built. Bulk mail without those is risky for your sender reputation and, in many places, unlawful. One-click unsubscribing with that header is defined in [RFC 8058](https://www.rfc-editor.org/rfc/rfc8058), and mailbox providers publish [sender guidelines](https://support.google.com/a/answer/81126) that expect easy unsubscribing.

The specification for the marketing suite plans a full sending setup with your own relay in a later wave. Treat it as a plan. The [roadmap](/roadmap/) shows where things stand.

## What should you check before you send elsewhere?

Run through a short list before each mailing. Open "May be mailed" and confirm that the count looks right. Check that the export goes to the list you intended. Make sure your sending tool adds a working unsubscribe link and your postal details where the law asks for them. Send a test to yourself first. After sending, come back to obop the same day while the results are at hand. These steps are not enforced by obop, so decide who does them.

## What is it good for today?

It works as the record beside your sending tool. A practical routine:

1. Keep contacts and consent in obop, with a date and a source for each.
2. Export the "May be mailed" contacts as CSV and send with your mail tool.
3. Mark the campaign as sent, then enter the results.
4. Set people who unsubscribed to opted out, and bounced addresses to bounced.

Do step 4 every time. Nothing synchronises for you, so a stale list will mail someone who said no. If you only want one tool that sends and tracks, this package is not it yet.

The source is in the [obop repository](https://github.com/SpaceCorps/obop) under the AGPL, and you can try it on your own machine with [getting started](/docs/getting-started/).

## What to read next

- [The obop Website package](/blog/obop-website-package/).
- [Contacts and products](/blog/contacts-and-products-base/).
- [Connectors, webhooks and GDPR data flows](/blog/connectors-webhooks-and-gdpr-data-flows/).
- [What obop is and is not yet](/blog/what-obop-is-and-is-not-yet/).
