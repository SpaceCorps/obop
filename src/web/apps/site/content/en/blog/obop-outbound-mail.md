---
title: "Outbound mail in obop: servers, templates and the delivery log"
description: "How obop queues outbound email: SMTP or provider mail servers, templates, retries, a delivery log without message bodies, agent approval and what is missing."
date: "2026-12-31"
author: "obop"
---

Outbound email is where business software most easily causes harm: a wrong recipient cannot be called back. obop has a built-in mail module that queues every message, logs what happened to it and keeps the text out of sight. This post explains mail servers, templates, retries, what AI agents may do and what is not built.

## What is the mail module?

The module is called `mail` and lives in the [obop-mail crate](https://github.com/SpaceCorps/obop/tree/main/src/crates/kernel/obop-mail). Its [specification](https://github.com/SpaceCorps/obop/blob/main/docs/spec/mail.md) calls it a first slice and marks the design as proposed, not ratified. It has three models: mail servers, outbound messages and templates.

The most important fact comes first. No part of obop sends mail through it yet. Invoices, helpdesk replies, signing requests, password resets and notifications do not use it. The send command works, and each of those features still needs its own change. If you expect invoices to go out by email today, they will not.

You can queue a message yourself from the [command line](/docs/reference/cli/):

```bash
obop call outbound_mail send to=a@example.com subject=Hi body=Text
```

The same command is `POST /api/outbound_mail/send` over the [REST API](/docs/reference/rest-api/), and an MCP tool named `outbound_mail.send`. It never sends inside the call. It checks the addresses, picks a server, queues the message and returns an id.

## How do you set up a mail server?

Administrators open Customize, then Mail. A server is one of two kinds. The first is your own SMTP relay, with a host, a port, a user name, a password and a security setting of `starttls`, `tls` or `none`. The second is a provider reached through a [Connectors](/docs/concepts/connectors/) connection: Postmark, SendGrid, Mailgun, Microsoft Graph or the Gmail API.

<figure>
<img src="/blog/obop-outbound-mail/mail-servers.png" alt="Real screenshot of the Mail tab on a local build with sample data: an enabled default SMTP server, a second server switched off and the delivery log below." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot from a local build in log-only mode, with invented servers.</figcaption>
</figure>

Each server has its sender name and address, an optional reply-to address, an optional footer and the message kinds it serves. One server can be the default. Send test sends a short message to an address you type and records the answer.

The relay password is stored encrypted and is never returned by any screen or interface. If you change the host without typing a new password, the stored one is forgotten, so a password is not sent to a relay it was not entered for. When the security is `starttls`, a relay that does not offer it is refused, with no fall back to plain text. [STARTTLS](https://www.rfc-editor.org/rfc/rfc3207.html) and [implicit TLS](https://www.rfc-editor.org/rfc/rfc8314.html) are the two standard ways to protect this hop.

A relay on a private network address is refused unless a person switches on an explicit option for that server. An agent cannot switch it on at all.

## How do templates work?

A template has a key, such as `invoice`, a language, a subject and a text. Placeholders are names in double braces. The languages are English, German, French, Polish, Finnish, Swedish and Spanish. If there is no template in the requested language, the English one is used. If there is none, the call is refused.

<figure>
<img src="/blog/obop-outbound-mail/templates.png" alt="Real screenshot of the mail templates list on a local build with sample data: one English invoice template with a number placeholder in the subject." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of one invented template.</figcaption>
</figure>

A placeholder without a value stops the message. In a local test, sending the invoice template with a number but no name was refused with "the template needs a value for name". A customer never receives a letter that begins with braces. Placeholders are plain substitutions, with no conditions or loops.

## What happens after a message is queued?

A worker in the server process picks up queued messages when one arrives and every few seconds. A message moves through `queued`, `sending`, then `sent`, `failed` or `cancelled`.

A temporary failure, such as a network error or a busy relay, is retried after 1, 5 and 30 minutes, then 2 and 6 hours. After the sixth attempt, or at once on a permanent failure such as a refused recipient, the message is failed with the reason. The difference follows the [SMTP reply codes](https://www.rfc-editor.org/rfc/rfc5321.html): a 4xx code means try later, a 5xx code means do not.

Delivery is at least once. If the process crashes after the relay accepted a message and before obop wrote that down, it sends again with the same Message-ID. Sent, cancelled and failed messages are removed after 90 days unless `OBOP_MAIL_RETENTION_DAYS` says otherwise.

<figure>
<img src="/blog/obop-outbound-mail/deliveries.png" alt="Real screenshot of the deliveries list on a local build with sample data: four messages with recipient, mail server, kind and sent status." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of the delivery log. Nothing was actually sent: the server ran in log-only mode.</figcaption>
</figure>

The log never shows the body. The text is stored sealed and erased once the message is sent or cancelled. No list or read returns it, not even to a platform administrator.

For a demo or a sandbox, set `OBOP_MAIL_SINK=log`. Nothing leaves the server, each message is marked sent with the reply "logged only, not sent", and the server says so at start. That is how the screenshots here were made. Remember to unset it in production, because a status of sent then means nothing left.

## What may an AI agent do?

An agent cannot quietly send mail. Sending, retrying and testing need a person's approval. Creating, changing or deleting a mail server or a template is only a proposal too, because a server decides where later messages and the stored password go, and a template decides what they say. In a local test, an agent token that tried to create a mail server got an approval request with a plan id and nothing changed. [Approvals for agents](/docs/agents/approvals/) describes the loop.

An agent that reads the log sees stand-ins such as `TO_8` and `SUBJECT_7` in place of addresses and subjects. This is obop's [masking of personal data](/docs/agents/masking/). The error and reply texts are masked too, because a relay often repeats the recipient.

## What about privacy and providers?

With a provider, a message leaves only if the connection is connected, has a recorded legal basis and allows the fields `to`, `subject` and `body`. Each release is written to a data flow log before the request goes out, without the content. A relay you run yourself is not logged as a flow. The principles behind this are in [GDPR Article 5](https://gdpr-info.eu/art-5-gdpr/), though software alone does not make you compliant.

A [free trial](/blog/obop-pricing-and-hosting/) sends no mail at all.

## What is not built yet?

- No HTML mail and no attachments.
- No DKIM signing and no sender domain check. Set up [SPF](https://www.rfc-editor.org/rfc/rfc7208.html) and [DKIM](https://www.rfc-editor.org/rfc/rfc6376.html) at your relay or provider.
- No unsubscribe header, blocklist or opt-out suppression. Do not use it for marketing.
- Only ASCII addresses, at most 50 recipients per message.
- Nothing has been sent to a real relay or provider by the project's tests. SMTP was tested against a local stand-in, and each provider against a fake HTTP server.

So send a test to your own address first, and read the delivery log. If you want the general picture of how a message travels between servers, the video [What is SMTP](https://www.youtube.com/watch?v=PJo5yOtu7o8) by PowerCert Animated Videos explains the protocol. It is not about obop.

## What to read next

- [Connectors, webhooks and data flows](/blog/connectors-webhooks-and-gdpr-data-flows/).
- [Masking personal data from AI agents](/blog/masking-personal-data-from-ai-agents/).
- [Email marketing records](/blog/email-marketing-in-obop/), which also send nothing.
- [Self-hosting and operations](/docs/reference/self-hosting/), before you rely on any of this.
