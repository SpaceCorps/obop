---
title: "How obop lets AI agents propose and people approve"
description: "In obop an AI agent that asks to post an invoice gets a plan id and changes nothing; a person approves it on the Approvals page. The loop, step by step, and limits."
date: "2026-12-14"
author: "obop"
---

AI agents that approve their own work are a risk for any business system. In obop an agent can prepare work and propose the steps that cannot be undone, but a person decides. This post walks through that approval loop as it exists in the code today: what an agent can do alone, what it can only propose, what a person sees before they approve, and where the loop is still limited.

## What an agent can do on its own

An agent is anything that calls obop with an agent token: an MCP client, a script that calls the REST API, or the command line. It works on the same records, through the same commands, as a person. The [agents overview](/docs/agents/) names four rules: the token is scoped to permission groups, personal data comes back masked, commands that need approval are only proposed, and REST, MCP and the CLI go through one dispatcher.

Ordinary commands run at once, within the groups on the token. Creating a lead, qualifying it or updating a draft invoice are examples. The [token page](/docs/agents/tokens/) explains why a token can only narrow what its owner may do: asking for a group the owner does not hold is refused. The [masking page](/docs/agents/masking/) explains why the agent sees `EMAIL_1` and not the address itself.

## Which steps need approval

A module marks an action with `approval = true` when it cannot be undone or moves money. The [approval loop page](/docs/agents/approvals/) lists what is marked in the built-in modules: `invoice.post`, `party.erase`, several connection actions and some mileage actions. Bundled packages add posting accounting entries, refunds, sending campaigns, publishing website content, signing and paying expenses. Every `delete` is included, and so are installing, updating and removing modules, and administering accounts.

The permission and the approval are two different things. [Workflows and approvals](/docs/concepts/workflows-and-approvals/) puts it this way: permission says what an agent may try, approval says what it may do without a person. An agent can hold the permission to post invoices and still only propose each posting.

The [Invoicing app page](/apps/invoicing/) shows the same fact to a reader who is not a developer: the Post card carries the note "AI needs a person's approval".

<figure style="margin:1.5rem 0">
<img src="/blog/how-obop-agents-propose-and-people-approve/invoicing-app-page-agents-section.png" alt="Screenshot of the Invoicing app page on the obop website, run locally: the cards Post and Cancel, where Post is marked AI needs a person's approval, and the start of the section AI agents and this app." width="1376" height="880" loading="lazy" style="max-width:100%;height:auto">
<figcaption>The Invoicing app page on this site, captured from a local build. Real page, not a design preview.</figcaption>
</figure>

## The loop in four steps

The loop has the same shape on every surface.

1. **The agent calls the command.** It is the same call as for any other command.
2. **The server answers with a plan and changes nothing.** Over REST that is `202 Accepted` with `{"approval_required":true,"plan_id":"..."}`, a status code that [HTTP defines](https://www.rfc-editor.org/rfc/rfc9110#name-202-accepted) as accepted but not yet acted on. Over MCP the tool result carries `"status":"approval_required"` and an instruction to ask a person. The CLI prints `ApprovalRequired` with the plan id and exits with status 1.
3. **The agent tells a person.** It cannot approve its own plan: an agent token that tries gets a 404. It can read the state of its plan with `plan.get`.
4. **A person decides, and the action runs.** The server checks again that the approver holds the action's group and that the record still allows the change.

Here is step 2 over REST, from the docs, with a draft invoice:

```bash
curl -si -X POST http://127.0.0.1:8080/api/invoice/post \
  -H "Authorization: Bearer $AGENT_TOKEN" -H 'content-type: application/json' \
  -d '{"id":"01a1464f-b0cb-7689-be17-2311cd62d24c"}'
```

We repeated this on a local build with the sample data, using an agent token with the groups `base.user`, `invoicing.user`, `invoicing.manager` and `crm.user`. The answer was `202` and a plan id, and the invoice stayed a draft. For that token `GET /api/commands` listed 49 commands, 10 of them marked `needs_approval`. Those counts come from our own demo instance and will differ with other modules and groups.

## What the person sees

The back office has an Approvals page, with a count of waiting requests in the top bar. A request opens as a short sentence, "An agent asks to post customer invoice", with each field shown from and to. In our run the only change was the state, from Draft to Posted. It also says who asked, when, and when the request expires. The buttons say what will happen: "Approve and post" or "Reject".

<figure style="margin:1.5rem 0">
<img src="/blog/how-obop-agents-propose-and-people-approve/approvals-page-waiting-request.png" alt="Screenshot of the obop back office on a local build with sample data: the Approvals page lists one waiting request to post a draft invoice, and the side panel shows the state change from Draft to Posted with the buttons Reject and Approve and post." width="1920" height="1200" loading="lazy" style="max-width:100%;height:auto">
<figcaption>The Approvals page of a local build, with sample data. A real screenshot of the request created by the REST call above.</figcaption>
</figure>

The docs add details that make approval a real look and not a click. A field the person may not read shows only "Set, not shown to you". If the record changed after the request was opened, the approval is refused and the request stays waiting, so a person only approves what they saw. Reject takes an optional reason of up to 300 characters, and the agent reads it. Scripts can do the same with a person's token through `POST /api/plan/approve`, which accepts a `seen_version` to approve only what was shown.

## Over MCP and the CLI

An MCP client sees the same commands as tools named `<model>__<command>`, for example `invoice__post`. A tool that needs approval says "Needs human approval" in its description, and the result has `isError` set to `false`, because a proposal is not a failure. The [MCP page](/docs/agents/mcp/) recommends telling the agent to treat `approval_required` as "stop and ask a person". The [Model Context Protocol](https://modelcontextprotocol.io/) itself is an open standard for connecting AI clients to tools.

The [CLI page](/docs/agents/cli/) shows `obop commands`, which marks each approval-only command with `[needs approval for agents]`. In our run it printed that note for `invoice.post` and `invoice.delete`. There is no `approve` command in the CLI; a person approves over REST or in the web app. The [REST page](/docs/agents/rest/) lists `202` among its status codes.

## Limits, honestly

The docs state these limits themselves, and we repeat them:

- A pending plan is kept for 7 days and then forgotten; approving it afterwards answers 404 and the agent must propose again.
- One agent can have 100 requests waiting. The 101st is refused until some are decided.
- The back office reads the count when the page is opened, when the window gets focus and once a minute. It does not push a message to a phone, so you tell the person by another channel.
- Agent tokens do not expire. The owner can revoke each one, and the [safety page](/docs/agents/safety/) says what to do if one leaks.
- The browser sign-in (OAuth) for MCP clients is built, but tried only against our own test client and automated tests, not against Claude Desktop, claude.ai or Claude Code.
- An audit view of what an agent did is on the [roadmap](/roadmap/), not built.

One more caution from our own reading: the agents overview page still lists a pending-approvals screen under "not built yet", while the code and the approval loop page have it. We took the code as the truth here, and the docs need a fix.

## Where this comes from

The design is written down in [docs/spec/ai.md](https://github.com/SpaceCorps/obop/blob/main/docs/spec/ai.md), which says agents create and edit drafts and that posting, paying and changing bank details need a human. The checks live in the command layer, in [crates/kernel/obop-commands](https://github.com/SpaceCorps/obop/tree/main/src/crates/kernel/obop-commands). The owner's rulings and the decision register are in [docs/DECISIONS.md](https://github.com/SpaceCorps/obop/blob/main/docs/DECISIONS.md). The approval engine in the AI spec, with policies such as approve-by-role, is planned for a later wave; what runs today is the `approval = true` mark described above.

If you prefer to watch an explainer first, IBM Technology has a video on the idea behind MCP: [What is MCP? Integrate AI Agents with Databases & APIs](https://www.youtube.com/watch?v=eur8dUO9mvE). It is a third-party video about MCP in general, not about obop.

<figure style="margin:1.5rem 0">
<img src="/blog/how-obop-agents-propose-and-people-approve/docs-approval-loop-page.png" alt="Screenshot of the obop documentation page The approval loop, captured from a local build of the website: the heading, the list of steps that need approval and the start of the loop." width="1376" height="880" loading="lazy" style="max-width:100%;height:auto">
<figcaption>The approval loop page in the docs, the source for the steps above. A real page, captured locally.</figcaption>
</figure>

## What to read next

Read [the approval loop](/docs/agents/approvals/) end to end, then [create an agent token](/docs/agents/tokens/) with the fewest groups that work. For the invoice that an agent proposes, the earlier post [E-invoicing for Germany and Sweden](/blog/e-invoicing-for-germany-and-sweden/) shows what obop plans to do once an invoice is posted. The code is public in the [obop repository](https://github.com/SpaceCorps/obop).
