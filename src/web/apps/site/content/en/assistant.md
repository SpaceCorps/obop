---
title: "The AI assistant"
description: "The AI assistant in the back office of obop: what it can do, the four levels of how much it may do alone, what it cannot reach, what leaves your instance, and how to run it with your own key."
lead: "Ask about your own records in plain words, or say what should change. You choose how much it may do alone, and only a person can approve."
eyebrow: "In the back office"
---

The back office of obop has an AI assistant. It is part of the free AGPL-3.0-only release, like everything else in obop. It answers once the person who runs the instance has connected an AI model to it: see [Run it with your own key](#run-it-with-your-own-key).

## Where it stands today

- The assistant is new. We have tested it against a script that stands in for the AI model, not yet against a real model.
- The free trial has no AI model connected, so the assistant does not answer there.
- Hosted plans that include an AI allowance are a proposal. They are not decided, not offered and not charged; see [Pricing](/pricing/).

## What it can do

Open it with the _AI assistant_ button in the top bar, or with Ctrl+J (Cmd+J on a Mac), and write what you want to know or what should happen.

<figure class="shot">
<img src="/pictures/assistant/chat.en.png" alt="The assistant in the back office. A person asks which leads are still open and gets a list of four with their total. Then the person asks for a new lead for a café, and a card says that this change is waiting for approval." width="640" height="760" loading="lazy">
<figcaption>The real back office with sample data. The answers in this picture come from a script, not from an AI model.</figcaption>
</figure>

- **It answers from your records.** Ask which leads are still open and what they are worth together. It sees names and email addresses only as placeholders, so it cannot look up a contact by name: ask by the title of a lead or the number of an order. A line above the answer opens and shows which tools it used.
- **It creates and changes records.** A contact, a task, a quotation. How much of that happens without asking you is your choice, see below.
- **It uses the same commands as you.** Every app brings its commands along, so the assistant can work with a new app too.
- **It has your permissions and never more.** An app or a record that is closed to you is closed to the assistant when it works for you.

## How much it may do alone

An administrator picks one of four levels for the whole instance, under _Customize, AI_. A new instance starts with _Assistant_.

<div class="levels">

| Level          | Happens at once                       | Waits for a person                                                                                                        |
| -------------- | ------------------------------------- | ------------------------------------------------------------------------------------------------------------------------- |
| Read only      | Reading and answering                 | Nothing. It cannot change anything.                                                                                       |
| Read and draft | Reading, creating and editing records | Nothing. It cannot confirm, send, pay or delete, and it cannot move a status.                                             |
| Assistant      | Reading and answering                 | Every change                                                                                                              |
| Full           | Reading, creating and editing records | Every other step [it can reach](#what-it-cannot-reach), such as confirming an order, moving a status or deleting a record |

</div>

<figure class="shot">
<img src="/pictures/assistant/levels.en.png" alt="The AI page in Customize: a switch that turns the assistant on, and a slider with the four stops Read only, Read and draft, Assistant and Full. It stands on Assistant." width="688" height="442" loading="lazy">
<figcaption>The four levels in Customize.</figcaption>
</figure>

## It never approves its own changes

A change that waits is in your approvals inbox. The request shows what would change, who asked and when. Only a person can approve or reject it, and only a person who has the permission for that change. The assistant has no way to approve anything, and it cannot change its own level.

<figure class="shot">
<img src="/pictures/assistant/approval.en.png" alt="A request in the approvals inbox: an agent asks to create a lead with an expected revenue of 4800.00, the stage New and the title Café Nordlicht: new tables. Below are the buttons Reject and Approve and create." width="448" height="420" loading="lazy">
<figcaption>The change from the first picture. Nothing is created before a person presses the button.</figcaption>
</figure>

A request that nobody decides ends after 7 days, and nothing has happened.

## What it cannot reach

At every level, and whoever asks, these are not among its tools:

- users and their permissions, passwords, keys, tokens, signed-in devices and the ways to sign in
- the security log, the connections to other systems, and installing or updating apps
- the HR app, and payroll or credit scoring if an app ever adds them
- every step that needs the permission of a manager, an approver or an administrator, for example posting an invoice

You do those yourself, in the same back office. The apps Timesheets, Planning and Expenses are not on this list: there it works with your permissions, as everywhere else.

## What leaves your instance, and where it goes

An AI model does not run inside obop. To answer you, your instance sends text to the model that was connected to it.

- **What you type is sent word for word**, together with up to 30 earlier messages of the same chat and a description of its tools.
- **What a tool returns is sent too, with personal data replaced.** A field that is marked as personal data arrives as a placeholder such as `CONTACT_NAME_1`. Fields marked as sensitive, such as HR and health details, are left out. Your instance puts the real names back before it shows you the answer.
- **Free text is sent as it is.** A title or a description is not marked as personal data, so a name that somebody typed there is not replaced. The same is true of your own messages: do not type what the model must not see.
- **Where it goes is your choice on your own server.** The text goes to the one address you set, and to no other. SpaceCorps is not on that path.

obop keeps your chats in the database of your instance. How long the provider keeps what it received is set by the provider's terms. In obop only you can open your chats, not even an administrator can; a person who runs the database itself can read them. An administrator sees in the security log when and how often you used the assistant, but not what you wrote. You can delete a chat at any time. obop does not delete old chats by itself yet.

## Run it with your own key

On your own server the assistant needs two more settings: the address and the key of a model provider. With Docker, remove the old container and start it again with the command you used before, the same image and every setting it had. Only the two `OBOP_AI` lines are new:

```bash
docker rm -f obop
docker run -d --name obop -p 8080:8080 \
  -e OBOP_DATABASE_URL=postgres://user:password@host:5432/obop \
  -e OBOP_AI_BASE_URL=https://api.anthropic.com \
  -e OBOP_AI_KEY="$YOUR_KEY" \
  obop
```

`docker rm` removes the container, not your records: they are in PostgreSQL. With Docker Compose, add the two settings in `docker-compose.yml` under `environment` of the service `obop` and run `docker compose up -d`.

The address must understand the Anthropic Messages API; it can also be a proxy of your own. It must start with `https://`, have a valid certificate and lead to a public IP address: obop refuses an address in a private network or on the same machine. The provider bills you directly, and obop adds nothing to that. Every setting is in the documentation, under [Use the AI assistant](/docs/assistant/). If you do not want it, `OBOP_AI=off` takes it out of the instance.

Would you rather use an agent that you already have? Give it a token of its own: see [Agents](/docs/agents/).
