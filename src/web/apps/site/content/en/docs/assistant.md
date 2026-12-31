---
title: "Use the AI assistant"
description: "How to use the AI assistant in the obop back office and how to set it up: ask, approve what it proposes, choose its level, connect a model with your own key, and what its messages mean."
lead: "For everybody who works with the assistant, and for the person who sets it up."
---

What the assistant can do, what it cannot reach and what leaves your instance is on the page [The AI assistant](/assistant/). This page is the manual.

## Ask it something

1. Choose _AI assistant_ in the top bar, or press Ctrl+J (Cmd+J on a Mac). A panel opens beside the page you are on. On a very narrow phone the button is in the account menu.
2. Write a question or an order and press Enter. Shift+Enter starts a new line.
3. Read the answer. The line _Used 1 tool_ opens and shows which command ran, what it was given and what it returned.

While the assistant works, the send button reads _Stop_. Choose it to stop the answer: the assistant starts nothing more. What it has already changed stays changed, and the chat says that you stopped it and what had been done by then.

In what it reads from your records, the assistant sees names, email addresses and other fields marked as personal data only as placeholders. So it cannot look for a contact by name: give it something else to go by, such as the title of a lead or the number of an order. In the answer you see the real names again. What you type, and free text such as titles and descriptions, it sees as written: see [What leaves your instance](/assistant/#what-leaves-your-instance-and-where-it-goes).

_Open as a full page_ shows the same chat on a page of its own, with your earlier chats beside it.

## Decide what it proposes

At the level _Assistant_ every change becomes a request.

1. In the chat a card says _Waiting for your approval_. Choose _Review_.
2. The request shows what would change. _Approve and create_ (or _Approve and save_, _Approve and delete_) does it. _Reject_ drops it, with a reason if you want to give one; the assistant can read the reason.

The same requests are on the page _Approvals_, behind the button with the check mark in the top bar. The number on it is the number of requests that wait for you. See [The approval loop](/docs/agents/approvals/).

## Your chats

Open _Chats_ at the top of the panel to search, rename or archive conversations. To delete one, choose the trash icon beside it and confirm.

- Only you can open your chats in obop.
- _Delete_ removes a chat and its messages from the database for good. A backup that was made earlier still holds them.
- obop does not delete chats by itself. It has no time limit for them yet.

## Choose how much it may do alone

You need the permission of an administrator (`platform.admin`). Open _Customize, AI agents_, move the slider and choose _Save_. The button beside the message field opens the same slider; there a choice counts when you press _Set for everyone_. _Full_ is asked about first, in both places.

There is one level for the whole instance, so it counts for everybody. A change made with the slider is written to the security log.

## Connect a model

The assistant needs the address and the key of a service that understands the Anthropic Messages API. Set both on the server and start obop again; [Run it with your own key](/assistant/#run-it-with-your-own-key) shows how with Docker:

```bash
OBOP_AI_BASE_URL=https://api.anthropic.com
OBOP_AI_KEY=your-key
```

| Variable               | What it does                                                                                                                                                                                                                                                                | When it is not set                                         |
| ---------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------- |
| `OBOP_AI_BASE_URL`     | The address of the model provider, or of a proxy of your own. It must start with `https`, have a valid certificate and lead to a public IP address: an address in a private network or on the same machine is refused. obop sends its questions to `/v1/messages` below it. | The assistant says _AI is not set up_.                     |
| `OBOP_AI_KEY`          | The key for that address. obop never shows it or writes it to a log.                                                                                                                                                                                                        | The assistant says _AI is not set up_.                     |
| `OBOP_AI_EU`           | `1` says that the model service, and everything behind it, keeps the data in the EU. obop cannot check it: it is your own statement. It only matters when _EU only_ is switched on in the app _Connectors_.                                                                 | With _EU only_ on, the assistant sends nothing.            |
| `OBOP_AI_MODEL`        | The name of the model.                                                                                                                                                                                                                                                      | The first of `OBOP_AI_MODELS`, or else `claude-sonnet-5-6` |
| `OBOP_AI_MODELS`       | A list of model names with commas between them, at most 16. An administrator can then choose one of them under _Customize, AI agents_.                                                                                                                                      | Only the one model                                         |
| `OBOP_AI_AUTONOMY`     | The level until an administrator chooses one: `0` Read only, `1` Read and draft, `2` Assistant, `3` Full.                                                                                                                                                                   | `2`                                                        |
| `OBOP_AI`              | `off` takes the assistant out of the instance. No screen can switch it on again.                                                                                                                                                                                            | The assistant is there.                                    |
| `OBOP_AI_TURNS`        | How many answers the whole instance works on at once, from 1 to 64. A question that finds no free place waits for one for up to 30 seconds.                                                                                                                                 | `32`                                                       |
| `OBOP_AI_PROMPT_CACHE` | `off` leaves out the marks that let the provider keep the repeated part of a request for a few minutes and read it at a lower price. For an address that refuses the marks.                                                                                                 | On                                                         |

- **Set a spending limit at the provider.** obop limits the size of one answer (see below), but it does not limit the money you spend.
- **Allow the address.** If an administrator keeps a list of allowed hosts in the app _Connectors_, the host of the address must be on it. If data flows are switched off there, the assistant is off too.

## Switch it off

An administrator switches it off for everybody under _Customize, AI agents_ with _Turn the AI assistant on_. The button in the top bar is gone then. On the server, `OBOP_AI=off` does the same.

## Limits

- One answer may take 120 seconds, 8 questions to the model and 80,000 tokens. It may change 25 records at once.
- One person can send 20 messages a minute and have 3 chats answering at the same time.
- With a question, the assistant is given the earlier messages of the chat: at most 30 of them and at most 24,000 characters. In a chat that grows past that, the older half is left out.
- A request that nobody decides ends after 7 days.

## What the messages mean

The messages are in the language of the back office.

| Message                                                                                    | What it means                                                                                                                                                                                             |
| ------------------------------------------------------------------------------------------ | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| AI is not set up                                                                           | The address or the key is missing, or `https://` is missing in front of the address. See [Connect a model](#connect-a-model).                                                                             |
| The AI key was refused. An administrator must check it.                                    | The provider does not accept `OBOP_AI_KEY`.                                                                                                                                                               |
| The AI service does not know the model ...                                                 | `OBOP_AI_MODEL` names a model that the provider does not have.                                                                                                                                            |
| The AI service is unavailable. Try again later.                                            | The provider is busy or cannot be reached, or the account there has reached a limit or has no credit left. Or obop refuses the address, because it starts with `http://` or leads into a private network. |
| I stopped before finishing: ...                                                            | The answer reached one of the limits above. The message says what was changed until then. Ask for less at once.                                                                                           |
| Data flows are switched off for this instance.                                             | An administrator switched off all data flows in _Connectors_.                                                                                                                                             |
| The AI service's address is not on this instance's list of allowed hosts.                  | Add the host of `OBOP_AI_BASE_URL` to the list in _Connectors_.                                                                                                                                           |
| Many people are using the assistant right now, and it could not take your message in time. | The instance was already working on as many answers as it takes at once (`OBOP_AI_TURNS`) for as long as your message could wait. Nothing was saved or changed: send it again in a moment.                |
