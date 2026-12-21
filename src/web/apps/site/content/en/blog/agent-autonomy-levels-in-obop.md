---
title: "A slider for how much the agent does: autonomy levels in obop"
description: "obop has one setting for how far its AI agent goes: read only, read and draft, assistant or full. What each level allows, where to set it, what Full still refuses."
date: "2026-12-20"
author: "obop"
---

How much should an AI agent be allowed to do in a business system? In obop the answer is one setting with four positions, a slider for the autonomy of the agent, and the server enforces it through what the agent is offered and what happens to its calls, and not only through a request in a prompt. This post lists what each level allows, as the code reads after [pull request 306](https://github.com/SpaceCorps/obop/pull/306) and the review fixes that followed it. The decision behind it (D110) is still proposed, and nothing here has run against a real model. It is the second of three posts; the first is about [the agent itself](/blog/the-ai-agent-inside-obop/).

## What are the four levels?

The server gives each level a name and a sentence, and we quote them as they are:

- **0, Read only:** "Reads and answers; no change is offered to the agent."
- **1, Read and draft:** "Also creates and edits draft records; nothing is posted, sent or paid."
- **2, Assistant (the default):** "Proposes every change; each waits in the approvals inbox until a person approves it."
- **3, Full:** "Draft changes apply at once; anything that posts, sends or pays still waits for a person."

"Draft" here names a kind of command, a plain create or edit. It does not mean that the record is in a draft state; the section on Full says what it means in practice.

"AI-native", as we use the word, includes this: the limit on the agent is a setting of the product with four named positions, and the same command catalogue sits behind all four, narrowed by the level.

<figure style="margin:1.5rem 0">
<img src="/blog/agent-autonomy-levels-in-obop/diagram-four-levels-what-is-offered.png" alt="Diagram, not a screenshot: a table of the four levels against reads, drafts and everything else, showing for each whether it is not offered, applied at once or proposed to the approvals inbox." width="1100" height="416" loading="lazy" style="max-width:100%;height:auto">
<figcaption>A diagram, not a screenshot. Green happens when the assistant asks, blue waits for a person, grey is not offered.</figcaption>
</figure>

## How does the server enforce a level?

Every command has an effect, decided from its name, with one exception that is decided from its arguments. `get`, `list`, `search` and `history` are reads. `create`, `update`, `bulk_create` and `bulk_upsert` are drafts, unless the command is marked as needing approval. Everything else is a commit: an action such as posting or confirming, a delete, and anything that needs approval. A command the code cannot classify counts as a commit, which the source calls the safe reading.

The exception is a status. Some fields are governed: they move only through an action of their model, such as a lead's `stage` or an order's `state`, and the generated `update` accepts such a field and then runs that action for it. So the agent counts an `update` that names a status field of its model as that action, a commit, and not as an edit, and it does so even when the update names the value the field already has. An update that does not name a status field keeps the class of an edit. One that names a status field is refused or proposed as a whole, its other fields included. At level 1 the field is not shown in the tool at all, and a call that names it is refused as a whole: a title sent in the same update is not changed either, and the model is told to leave the status out to change the other fields. At level 3 a plain edit applies at once, but this call is proposed as a whole, so a rename sent together with a stage move waits in the approvals inbox with it, and one approval does both. If the move belongs to an action that a module wrote by hand, with a wrapper or a handler of its own, it cannot run together with an edit. The server then refuses the mixed call before any plan is made, and the model is told to send the status by itself.

The level then does two things. It decides what is offered: level 0 offers reads, level 1 offers reads and drafts, levels 2 and 3 offer everything. And it decides what is proposed instead of run: at level 2 every change, at level 3 only commits. What holds level 0 is the list. The server answers a name that was not offered with "there is no tool ... for you at this level", whatever the model says and whatever a record tells it to say, and at level 0 the list holds reads only. The code also has a check on the effect of a call that would refuse a write at level 0 with "read only: nothing can be changed at this level", but nothing that could reach it is offered there, so we do not count it as a second lock. The levels can be read from the server. This is the `value` of the answer of `ai.autonomy_get` (`POST /api/ai/autonomy_get`) on a local build, cut down: each level also carries its sentence from the list above, and two more fields of the current level are left out:

```json
{
  "autonomy": 2,
  "label": "Assistant",
  "stored": false,
  "levels": [
    { "level": 0, "label": "Read only" },
    { "level": 1, "label": "Read and draft" },
    { "level": 2, "label": "Assistant" },
    { "level": 3, "label": "Full" }
  ]
}
```

`"stored": false` means that no person has saved a level yet, so the default applies. The pull request's tests in `crates/obop/src/ai_tests.rs` script a model through REST with a real sign-in and check each level. With Read only, four write attempts are refused and nothing changes. With Read and draft, a create goes through while a delete and an action are refused. With Assistant, a create comes back as a proposal and the lead list of the [CRM app](/apps/crm/) stays empty until a person approves it. With Full, a create goes through while an action and a delete come back as proposals. Four more tests run an `update` that names a status field, a lead's `stage` and an order's `state`, at each level: refused at levels 0 and 1, a proposal at levels 2 and 3. We read those tests and did not re-run them for this post.

## Where is the level set, and who can set it?

There are five places, and they write the same setting or hand it over.

1. **The first-run step.** After the first administrator is created, the set-up page asks "How much should your agents do for you?" and offers Save and continue or Decide later. The step appears only when the assistant is on; if the new administrator must first set up two-factor, the set-up card asks later.
2. **The set-up card** on the home page, shown to administrators, has a step, "Choose how much the agent does", that ticks once a person has saved a level.
3. **Customize, AI** has a switch to turn the assistant on and the same slider, with a Save button.
4. **The chip beside the composer** in the AI panel opens the slider. Only a person who may change the level sees it. A move there is saved once, when you make the choice, and there is no Save button. If the server refuses it, the chip shows an error and goes back to the level that is stored.
5. **The sign-up app** of the planned hosted service has the slider too and hands the level to the new instance as its starting level.

<figure style="margin:1.5rem 0">
<img src="/blog/agent-autonomy-levels-in-obop/first-run-step-agent-level.png" alt="Screenshot of the first-run step of a local obop instance: the question How much should your agents do for you, a slider with the four stops Read only, Read and draft, Assistant and Full, and the buttons Save and continue and Decide later." width="1100" height="720" loading="lazy" style="max-width:100%;height:auto">
<figcaption>A real screenshot of the first-run step on a local build of the pull request branch, at the default position, Assistant.</figcaption>
</figure>

The slider works from the keyboard, with the arrow keys, Home, End, Page Up and Page Down, and a sentence under it says what the position means. The slider's own words are not the server's sentences quoted above, and they say more. For Full they read: "Creates and edits records at once. Posting, sending, paying, deleting and moving a status still wait for you. It can never approve anything or touch users and keys."

<figure style="margin:1.5rem 0">
<img src="/blog/agent-autonomy-levels-in-obop/customize-ai-slider-at-full.png" alt="Screenshot of the Customize page, AI tab, on a local build: the switch Turn the AI assistant on, the slider moved to Full with its sentence about drafts, and a Save button that has not been pressed." width="1100" height="720" loading="lazy" style="max-width:100%;height:auto">
<figcaption>A real screenshot of Customize, AI. We moved the slider to Full and did not press Save. The sentence under the slider was reworded after the picture was taken, and the one quoted above is the current one.</figcaption>
</figure>

The level is stored with the instance's settings: one level for the whole instance, not one per person or per module. Until a person saves one, it is Assistant, or the value of the environment variable `OBOP_AI_AUTONOMY` (0 to 3) if the operator set it. Any signed-in person can read the level. Only an administrator, a holder of `platform.admin`, can change it: a test in the pull request has a person without that group get a 404 for `ai.autonomy_set`. Each change goes to the security log as "from X to Y". The agent cannot change its own level, because the assistant's own commands are not in its tool list.

## What does Full still refuse?

Full is not unsupervised. Three things stay true at Full.

1. **A commit is still a proposal.** Confirming an order, deleting a record, an edit that moves a status and anything marked as needing approval comes back as a plan that waits in the [approvals inbox](/docs/agents/approvals/), the rule of [workflows and approvals](/docs/concepts/workflows-and-approvals/). Posting an invoice in the [Invoicing app](/apps/invoicing/) is a different case. It needs `invoicing.manager`, an approving group, so the assistant is not offered it at all, and there is no plan to wait for. A person posts it.
2. **Some things are never offered, at any level:** accounts and sign-in settings, keys and tokens, devices, connections that hold credentials, the security log, the assistant's own chats and settings, the instance brand, billing, HR, payroll and credit scoring, and every command that needs an administrative or approving group, such as a group whose name ends in `.admin`, `.manager`, `.approver`, `.officer` or `.owner`. That covers installing or removing modules, and it holds even for a person who has such a group, who uses those rights themselves. The plan commands are not tools either, except `plan.get`, so approving or rejecting a plan is never the agent's. The comment in the code ties the billing, HR and credit-scoring part to [Article 22 of the GDPR](https://gdpr-info.eu/art-22-gdpr/), on decisions taken only by automated means; that is not legal advice.
3. **The caps of a turn stay:** 8 model calls, 80,000 tokens and 120 seconds, and at most 8 tool calls in one step. Masking does not depend on the level either: a field that a module has marked as personal data reaches the model as a placeholder at all four levels, as the [masking page](/docs/agents/masking/) describes. Typed text and unmarked fields are not masked at any level.

What Full changes is the draft. At levels 1 and 3 a plain create or edit applies at once, to any record the person may change, and nobody approved it. That is the price of those levels. Nothing in the code marks a field as money or a payee, so a bank account in a model behind an ordinary user group is changed like any other field. A module that holds such data should put it behind a manager or approver group, and the assistant is never given one. A setting in the instance can also take a whole module out of the agent's reach, `ai.disabled_modules`; there is no screen for it yet.

We read the OWASP entry on [excessive agency](https://genai.owasp.org/llmrisk/llm062025-excessive-agency/) as three separate causes: excessive functionality, excessive permissions and excessive autonomy. The tool list answers the first, the person's own groups together with the rule that keeps administrative and approving groups from the assistant answer the second, and the level, with the approvals behind it, answers the third. A level is a limit on what is possible, not a promise about what a model will choose. The repository's tests plant an instruction in a record and check that, at every level, a scripted model cannot be pushed past the level; that is a statement about the structure, and no real model has been in the loop.

## What is not built, and what is not verified?

There is no level per person or per module: the level is for the instance. Not built: changing the level from the chat. The spec foresees a phrase such as "be more careful" doing that, but today the agent cannot touch the setting at all. Not verified: any run against a real model. We have no data on how often a real model would propose something odd, or how a person copes with many proposals at level 2; the limits of 100 waiting requests per agent and 7 days are in the code, and whether they suit a real team is untested. The words of the slider exist in seven languages, and the six besides English are machine-drafted. The first-run step and the Customize tab were opened in a browser by us on a local build. The pull request lists a browser test of the panel as not done; [pull request 310](https://github.com/SpaceCorps/obop/pull/310) added one, against a scripted model. For an outside view of the range between a person doing everything and an agent doing everything, here is a third-party video: [4 Types of AI Agent Loops: From Human-Led to Autonomous](https://www.youtube.com/watch?v=4LINhsEZEDI) by IBM Technology. It is about agent loops in general, not about obop.

## What to read next

Read [the AI agent inside obop](/blog/the-ai-agent-inside-obop/) for what stands behind the slider, and [Hosted obop with an AI allowance](/blog/hosted-obop-with-an-ai-allowance-planned/) for the plans that are planned and not offered. The earlier post [How obop lets AI agents propose and people approve](/blog/how-obop-agents-propose-and-people-approve/) covers the approval loop, and the [safety page](/docs/agents/safety/) says what to do before an agent runs unattended. The [roadmap](/roadmap/) shows what is planned. For the rights the agent inherits, read the [agents overview](/docs/agents/), the [permission groups](/docs/concepts/permission-groups/) page and [agent tokens, scopes and revocation](/blog/obop-agent-tokens-scopes-and-revocation/).
