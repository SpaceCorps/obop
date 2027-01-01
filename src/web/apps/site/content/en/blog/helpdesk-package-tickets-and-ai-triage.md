---
title: "Helpdesk ticketing with AI triage in obop: states, roles and limits"
description: "The obop Helpdesk package: tickets, priorities, service-level policies, approval to close, and how an AI agent triages tickets without seeing who wrote them."
date: "2026-12-22"
author: "obop"
---

Helpdesk ticketing in obop is a small package: a ticket with a number, a priority, an assignee and four states, plus service-level policies you can attach to it. This post explains what a ticket holds, who may do what, how an AI agent can sort new tickets, and what the package does not do yet. The facts come from the `helpdesk` package file, the agent workflow page and the services specification.

## What is a ticket?

Install Helpdesk from the Marketplace tab under Customize, Modules, or from the command line with `obop modules install-from helpdesk`. The package is marked beta, version 0.5.3, and licensed AGPL-3.0-only. The [Helpdesk app page](/apps/helpdesk/) summarises it, and the definition is in [helpdesk.toml](https://github.com/SpaceCorps/obop/blob/main/src/packages/helpdesk.toml).

Every ticket gets a number such as `TCK-00042` from a series when it is created. It has a subject, a description, a category (question, incident, problem or feature request), a priority (low, normal, high or urgent) and a severity (minor, major or critical). It records the requester's name and email, the assignee, the dates it was opened, first answered, due and resolved, and a text for the resolution. The app opens on a kanban board, with a calendar by due date and a report of category against state.

Saved filters cover tickets that are not closed, unassigned tickets, your own and overdue ones. Because the whole app is described in one file, the list, form and board are generated from it. The [module manifest post](/blog/writing-an-obop-module-manifest/) explains that format.

<figure>
<img src="/blog/helpdesk-package-tickets-and-ai-triage/apps-helpdesk-page.png" alt="Real screenshot of the Helpdesk app page on a local build of the obop site, showing its name, maturity and version." width="1376" height="880" style="max-width:100%;height:auto">
<figcaption>Screenshot of the Helpdesk app page, from a local build of this site. It does not show a ticket board.</figcaption>
</figure>

## How does a ticket move from open to closed?

A ticket starts as `open`. The actions are few and each one is a typed command.

- **take** moves it to `in_progress`. If nobody is assigned, the person who took it becomes the assignee.
- **resolve** moves it to `resolved` and asks for a resolution text. It sets the resolved date to today if that is empty.
- **reopen** sends a resolved ticket back to `open` when the problem returns.
- **close** is for the `helpdesk.manager` group. An agent can only propose it, and a person approves.

A closed ticket cannot be changed. The package's own message says to open a new ticket if the problem comes back. The general idea of an agent proposing and a person approving is explained in [this post](/blog/how-obop-agents-propose-and-people-approve/) and on the [approvals page](/docs/agents/approvals/).

<figure>
<img src="/blog/helpdesk-package-tickets-and-ai-triage/diagram-ticket-states.png" alt="Diagram, not a screenshot: ticket states open, in progress, resolved and closed with the take, resolve, reopen and manager-only close actions." width="1200" height="630" style="max-width:100%;height:auto">
<figcaption>A diagram drawn for this post from the actions in helpdesk.toml.</figcaption>
</figure>

## What about service levels?

A `helpdesk_sla` record says how fast tickets of one priority should be answered and solved, as a first-response target and a resolution target in minutes. You can attach a policy to a ticket. Managers edit policies; agents read them.

Read this part carefully. The package description says the targets are recorded, not enforced or timed automatically. Nothing sends a warning when a target is close, and nothing calculates the due date from the policy. The `due_on` field is a date that someone sets, and the Overdue filter compares it with today. In the helpdesk sense a [service-level agreement](https://en.wikipedia.org/wiki/Service-level_agreement) is your own promise to your customers; obop does not promise any service level of its own.

A fuller engine with pausing, warnings and business calendars is written up in the [services specification](https://github.com/SpaceCorps/obop/blob/main/docs/spec/services.md). It is a plan, placed in a later wave, and it is not in the package today.

## How can an AI agent triage new tickets?

The [example workflows page](/docs/agents/workflows/) starts with this case. The agent gets a token with the `helpdesk.agent` scope and nothing else. It is asked to list open tickets that have no category, read each subject and description, set the category and priority, and report what it changed.

<figure>
<img src="/blog/helpdesk-package-tickets-and-ai-triage/docs-agent-workflows-page.png" alt="Real screenshot of the example workflows documentation page showing the helpdesk triage prompt, from a local build of the site." width="1376" height="880" style="max-width:100%;height:auto">
<figcaption>Screenshot of the example workflows page, from a local build of this site.</figcaption>
</figure>

Over MCP the tools are named after the model and command. The first call searches:

```json
{
  "filter": [
    { "field": "state", "op": "eq", "value": "open" },
    { "field": "category", "op": "is_null" }
  ],
  "limit": 25
}
```

That is the input of `helpdesk_ticket__search`. For each row the agent calls `helpdesk_ticket__update` with the id, a category and a priority. See [connecting over MCP](/docs/agents/mcp/) or [REST](/docs/agents/rest/), and [creating a token](/docs/agents/tokens/). The protocol itself is described at [modelcontextprotocol.io](https://modelcontextprotocol.io/). The same commands exist on the command line and over REST, as shown in [one command, three doors](/blog/one-command-three-doors-cli-rest-mcp/).

The limits are part of the design. Requester name, requester email and assignee are personal data, so an agent sees masked tokens instead of the values; see [masking tokens](/docs/agents/masking/). Helpdesk has no action that sends a message, so an agent with only this scope has no way to contact a customer. Replying stays with a person.

The prompt on the docs page also tells the agent not to change the state. Writing down the boundary matters, because a token with `helpdesk.agent` can update ticket fields, not only category and priority. The scope limits which app the agent reaches, not which fields your instructions meant. Read [safety best practices](/docs/agents/safety/) before you run it on real data.

## Who can see and change what?

Two groups matter. `helpdesk.agent` reads and writes tickets and reads service-level policies. `helpdesk.manager` edits the policies and may close tickets. There is no team model and no per-team visibility in the current package: a person with the agent group sees the tickets. If you need separate queues that others cannot read, this version does not give you that. Groups are explained in [permission groups](/docs/concepts/permission-groups/).

## What does it not do yet?

- **No channels in the package.** There is no inbound email, web form, chat hand-off or portal that creates tickets. The website contact form stores a form submission; it does not open a ticket.
- **No replies.** There is no message thread and no sending.
- **No timers.** Service-level targets are recorded only.
- **No teams, assignment rules, macros, merge or satisfaction ratings.** These are in the specification as later work.
- **Labels in other languages** are machine-drafted in German, French, Polish, Finnish, Swedish and Spanish.

That makes Helpdesk a good fit for a small support desk that types tickets in, or that creates them through the REST API from its own form. If you write such a bridge, use a narrow token and keep in mind that the requester fields are personal data.

## Where can I learn more about MCP?

[What is MCP? Model Context Protocol Explained](https://www.youtube.com/watch?v=vbqc7YddmBE), by DSwithBappy on YouTube, introduces the protocol an agent uses to call these tools. It is not an obop video.

## What to read next

- [Agent autonomy levels in obop](/blog/agent-autonomy-levels-in-obop/).
- [The AI agent inside obop](/blog/the-ai-agent-inside-obop/).
- [CRM leads and pipeline](/blog/crm-pipeline-leads/), the sales-side counterpart.
- [Modules and the marketplace](/blog/modules-and-marketplace/).
- [What obop is and is not yet](/blog/what-obop-is-and-is-not-yet/).
