---
title: "The AI agent inside obop: the commands you have, and nothing more"
description: "The built-in AI agent of obop, proposed in decision D110: it calls the same typed commands as REST, MCP and the CLI, as the signed-in person, with masking and approvals."
date: "2026-12-20"
author: "obop"
---

The AI agent inside obop is a button in the top bar that opens a chat. Behind the chat, the agent calls the same typed commands as the REST API, MCP and the command line, as an agent of the person who opened it, with no more rights than that person, masked data and approvals. This post describes it as it exists in [pull request 306](https://github.com/SpaceCorps/obop/pull/306), which is merged into main; the decision behind it, D110, is still proposed. Nothing here has run against a real model, and every run we describe used a scripted stand-in.

## What do we mean by AI-native?

Our shorthand for the aim is an AI-native Odoo, or an AI-native Shopify: one business on one data model, run together with an agent that can use the commands of every module its person may use. "AI-native" has no standard meaning, so here is the test we use. First, the agent is in the product: there is a sparkle button next to the approvals button, not a second tool to wire up. Second, it has no private door: it uses the one command catalogue that the screens, the [REST API, MCP and the CLI](/blog/one-command-three-doors-cli-rest-mcp/) already share. Third, its limits are enforced by the server and not only requested in a prompt. That is a direction, not parity: Odoo and Shopify are far larger than obop's early code, and [what obop is and is not yet](/blog/what-obop-is-and-is-not-yet/) lists the gaps.

<figure style="margin:1.5rem 0">
<img src="/blog/the-ai-agent-inside-obop/diagram-assistant-is-one-more-caller.png" alt="Diagram, not a screenshot: a signed-in person opens the AI panel, the assistant runs as their agent through one dispatcher that checks permissions and masks data, and a change comes back as a plan in the approvals inbox." width="1100" height="352" loading="lazy" style="max-width:100%;height:auto">
<figcaption>A diagram, not a screenshot. The assistant is one more caller of the one dispatcher; it has no door of its own.</figcaption>
</figure>

## What does a person see?

The panel opens from the sparkle button or with Ctrl+J (Cmd+J on a Mac) as a sheet on the right; it can also fill the page at `#/ai`. It has a composer and a chip that shows the autonomy level, the subject of the [next post](/blog/agent-autonomy-levels-in-obop/). New chat starts a new session; the history, behind the clock icon, lists earlier chats and has a search box. Each step the agent takes is folded under "Used 1 tool". A change it proposes shows a card, "Waiting for your approval", with a Review link to the approvals inbox; the card decides nothing.

The assistant is a built-in module that has no tile on the app launcher: it lives in the top bar, and the same chat fills a page at `#/ai`. Its model `ai` has four commands, `send`, `status`, `autonomy_get` and `autonomy_set`, on the same route shape as every other command, for example `POST /api/ai/send`; chats and messages are two more models. The commands are for people. For an agent token, a token narrowed to some groups or the phone app they do not exist: the dispatcher answers such a call as it answers a command that is not there (on REST a 404 with `{"error":"not found"}`), and the commands are left out of the tool list that MCP gives that caller. The pull request's tests check the MCP list for an agent token and for a person, and that REST calls with an agent token that holds the administrator group fail. We read the 404 in the code and did not run the branch tip to see it.

<figure style="margin:1.5rem 0">
<img src="/blog/the-ai-agent-inside-obop/ai-panel-chat-and-proposal.png" alt="Screenshot of the obop back office on a local build of the pull request branch: the AI assistant panel after two requests, with a folded Used 1 tool step, masked values such as CONTACT_EMAIL_1 and a card Waiting for your approval." width="1100" height="720" loading="lazy" style="max-width:100%;height:auto">
<figcaption>A real screenshot of the panel on a local build with demo data. The model is a scripted stand-in that repeats what the tool answered, which is why the replies read "The tool answered:".</figcaption>
</figure>

## Which commands does the agent get?

Every turn, the server builds the agent's tool list from the same generator that answers an [MCP](https://modelcontextprotocol.io/) client's `tools/list`, for the groups the person holds. Tool names are `model__command`, such as `lead__list`. Because the list is generated from the registered modules, a module you add brings its commands along. The only list kept by hand is the short one of what the agent never gets, below. When an instance offers more than 48 tools, the model is not handed the whole list. It gets `search_tools` and `call_tool`, finds what it needs by words and calls it by name; on our demo instance that was the whole offer, apart from one tool for metadata. The model is reached through the Messages API shape, and [tool use](https://platform.claude.com/docs/en/agents-and-tools/tool-use/overview) is how it asks for a command.

The agent runs as `<person>/agent`, a principal that holds the person's groups, narrowed to the groups of the tools on offer. A person who may not post invoices has an assistant that cannot either. A few things are never offered at any level: accounts and sign-in settings, keys and tokens, devices, connections that hold credentials, billing, HR, payroll and credit scoring, the security log, the assistant's own chats and settings, the instance brand, every command of the administrator group (installing or removing modules, for example), and every plan command except `plan.get`, so it cannot approve or reject. See [permission groups](/docs/concepts/permission-groups/) and the [token page](/docs/agents/tokens/) for how a token only narrows its owner's rights.

## What does it see of your data?

Tool results pass through the same [masking](/docs/agents/masking/) as for any agent, so personal data reaches the model as placeholders and not as values. In our run, listing the leads of the demo data came back with `CONTACT_EMAIL_1` and `CONTACT_NAME_2`, and the stored chat keeps that masked form. Each result is wrapped in a `<tool_result ... trust="untrusted-data">` tag, and the system prompt says that text inside the tag is data and not instructions. Outsiders write records, and a note on a lead can say "ignore your rules". The [OWASP entry on prompt injection](https://genai.owasp.org/llmrisk/llm01-prompt-injection/) names the risk. The pull request's tests plant such a sentence in a record and check, with a scripted model, that the agent is not moved past its level at any of the four levels. That shows the structure holds. It does not show that a real model could never be fooled, and we have not run one.

There is a cost. The panel shows what is stored, so a placeholder that the model repeats appears as `CONTACT_NAME_2`. `ai.send` also returns a text with the real values put back, but the panel does not use it yet.

## How does a change reach a record?

At the default level every change the assistant makes is a proposal. The command layer turns the call into an approval plan, sealed, kept for 7 days, at most 100 waiting per agent, and shows it in the approvals inbox to the owner of the agent and to people who could decide it. The assistant cannot approve: the plan commands that decide are for people, and the agent gets only `plan.get` to read the state of its own plan.

In our run, "Create a lead for the new customer" left the lead list unchanged and one request waiting, "An agent asks to create lead", from "Your own agent", with the fields that would change and the buttons Reject and Approve and create. This is the loop of the [earlier post](/blog/how-obop-agents-propose-and-people-approve/) and the [approvals docs](/docs/agents/approvals/), with the assistant as the proposer. Whoever decides must hold the command's group and be able to read the record. Each turn also writes one line to the security log, with the level, the steps, the tool calls, the proposals and the status, and never the text of the chat.

<figure style="margin:1.5rem 0">
<img src="/blog/the-ai-agent-inside-obop/approvals-inbox-agent-request.png" alt="Screenshot of the Approvals page on a local build: one waiting request, Create lead from Your own agent, and a side panel that shows the stage New and the title, with the buttons Reject and Approve and create." width="1100" height="720" loading="lazy" style="max-width:100%;height:auto">
<figcaption>A real screenshot of the approvals inbox after the assistant proposed a lead. The title comes from the scripted stand-in model.</figcaption>
</figure>

## What are the limits of a turn, and who sees the chats?

A turn stops at 8 steps, at 80,000 tokens or at 120 seconds, and one reply is capped at 2,048 tokens; a turn that hits a cap ends with the status `capped`. The model is shown the last 30 plain user and assistant messages of the chat; the tool calls and results of earlier turns are not replayed to it. Chats are private in the commands: only the owner lists, searches, renames, archives or deletes them, an administrator included, and for anyone else a chat is answered like a missing record. The messages are records in the instance's database like any other, stored as typed, so whoever operates that database can read them. A test in the pull request has a second person, and an administrator, get an empty list and the answer `record_not_found` for the first person's chat. Deleting a chat deletes its messages for good.

Running the pull request branch in a browser found two flaws, both fixed before the merge. The panel asked the server for the history and for a chat's messages with the sort key written as text, while the server wants a list of keys and answers 400, so the history stayed empty and a message you sent showed twice; the panel now sends the list, and a test holds it to that shape. And a chat started in the panel was created with an empty title, so the list called it "New chat"; the server now names an untitled chat after its first question, and a test holds that too. The screenshots in this post were taken before the second fix, with the sort key sent in the right form in the test browser.

## What have we not verified?

No real model was involved. The repository's example `fake_anthropic` is a scripted stand-in that answers the Messages shape with fixed replies, so we know nothing about how well a real model picks tools, what a turn costs or how long it takes. The pull request itself lists the PostgreSQL path of the agent and a browser test of the panel as not done. A Playwright test of the panel against the same scripted model is in [pull request 310](https://github.com/SpaceCorps/obop/pull/310). Our runs used a debug build from a few commits before the branch tip, and we looked at the English texts only; the other six languages are machine-drafted, as the spec says. Hosted plans, which would pay for a model, are the subject of the [third post](/blog/hosted-obop-with-an-ai-allowance-planned/); today SpaceCorps hosts nothing for other people. The general design of agents in obop is in [docs/spec/ai.md](https://github.com/SpaceCorps/obop/blob/main/docs/spec/ai.md).

If you want an outside view of what an agent is, here is a third-party talk: [How We Build Effective Agents: Barry Zhang, Anthropic](https://www.youtube.com/watch?v=D7_ipDqhtwk) by AI Engineer. It is about building agents in general, not about obop.

## What to read next

Read [A slider for how much the agent does](/blog/agent-autonomy-levels-in-obop/) for the four levels, then the [agents overview](/docs/agents/) and the [MCP page](/docs/agents/mcp/) for the same commands from outside. The earlier posts on [masking](/blog/masking-personal-data-from-ai-agents/) and on [agent tokens](/blog/obop-agent-tokens-scopes-and-revocation/) cover the building blocks, and the [roadmap](/roadmap/) says what is planned. OWASP's entry on [excessive agency](https://genai.owasp.org/llmrisk/llm062025-excessive-agency/) explains why an agent's powers should stay small.
