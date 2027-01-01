---
title: "Knowledge base in obop: a team wiki of Markdown articles"
description: "How the obop Knowledge package works: a tree of Markdown articles, drafts and publishing, who can read what, what agents may do and what it lacks."
date: "2026-12-26"
author: "obop"
---

A knowledge base in obop is a wiki inside the same system as your contacts, jobs and invoices. The Knowledge package keeps articles in a tree, written in Markdown, with a draft and publish step. This post shows how to set it up, how access really works, and what it does not do. It is version 0.2.3 and marked beta.

## What is an article in obop?

The [knowledge.toml](https://github.com/SpaceCorps/obop/blob/main/src/packages/knowledge.toml) package has one model, the article. It has a title, a parent article, a body, a visibility setting, comma-separated tags, an author name, an order number among its siblings, a publish date and a state.

The parent field makes the tree. A top-level article has no parent, and a child shows its path, such as Staff handbook / First week checklist. The body is [Markdown](https://commonmark.org/), with an editor that has buttons for headings, bold, lists, quotes and links, and a preview. The author is you unless you change it, and it is classed as public directory personal data.

A [wiki](https://en.wikipedia.org/wiki/Wiki) is usually a set of linked pages that a group edits together. The video [Wikis in Plain English](https://www.youtube.com/watch?v=-dnL00TdmLY), by Common Craft on YouTube, explains the idea. It is not about obop. A [knowledge base](https://en.wikipedia.org/wiki/Knowledge_base) is the wider term for a store of written know-how.

## How do you install it?

```bash
obop modules install-from knowledge
```

It adds the groups `knowledge.user` and `knowledge.manager`. You can also pick it in the Marketplace tab under Customize. [Getting started](/docs/getting-started/) shows how to run obop locally, and [the module post](/blog/modules-and-marketplace/) covers installing, updating and rolling back packages.

## How do drafts and publishing work?

An article is draft, published or archived. A manager publishes a draft, and obop stamps the publish date the first time. Only the server sets that date. A manager can unpublish an article back to draft, or archive one that is out of date. No step brings an archived article back, so the screen asks before it does that.

<figure>
<img src="/blog/obop-knowledge-base-package/kanban.png" alt="Real screenshot of the articles board on a local build with sample data: draft, published and archived columns, with a Publish button on the drafts." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of sample articles grouped by state.</figcaption>
</figure>

The board groups articles by state, and there are quick filters for published and drafts. The publish step is a named action, as in [workflows and approvals](/docs/concepts/workflows-and-approvals/), so you cannot reach published by editing a field. Editing is different: anyone with `knowledge.user` can change the body of a published article, and publishing does not freeze it. If a procedure must not change without review, the package does not enforce that.

## How do you organise the tree?

Keep the top level short. A handbook, a set of service procedures and a page per team is a good start. Put each child under its parent, and use the order number to control the sequence of siblings.

<figure>
<img src="/blog/obop-knowledge-base-package/list.png" alt="Real screenshot of the article list on a local build with sample data: titles shown with their parent path, parent article, visibility and state columns." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of the list, which shows each article's path.</figcaption>
</figure>

Tags are one text field, not a separate list, so agree on spellings early. Use the search box and filters to find articles. The list can be exported as CSV, and the same data is in the [REST API](/blog/obop-rest-api-and-openapi/).

<figure>
<img src="/blog/obop-knowledge-base-package/article.png" alt="Real screenshot of an article open beside the list on a local build: its state, parent article and a Markdown preview of the body." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of a sample procedure with its Markdown preview.</figcaption>
</figure>

## Who can read an article?

This is the part to read twice. Each article has a visibility of private, workspace or public. The package description says plainly that visibility is a label for people to respect. It is not enforced. Everyone with the Knowledge groups can read every article, including one marked private.

The [roadmap](/roadmap/) repeats this. Do not put salary notes, passwords or health information in the wiki. Choosing public does not put an article on a website either. The package publishes a state inside obop, not a web page. See [permission groups](/docs/concepts/permission-groups/) for what groups do control.

## What can an AI agent do with articles?

Every command is available over [MCP](/docs/agents/mcp/), [REST](/docs/agents/rest/) and the command line, as [one command, three doors](/blog/one-command-three-doors-cli-rest-mcp/) explains. That makes a wiki useful to an agent: it can read the procedure and draft a new page. With a token in `OBOP_TOKEN`, listing the first twenty articles looks like this:

```bash
obop call knowledge_article list limit=20
```

Unlike posting an invoice, the package does not mark publish or archive as needing approval. An agent whose token holds `knowledge.manager` can run them directly. Give agents `knowledge.user` if you want people to publish. That way an agent can write drafts but not release them. Deleting is always only proposed by an agent, as the [approval loop](/docs/agents/approvals/) shows. The [token post](/blog/obop-agent-tokens-scopes-and-revocation/) explains how to narrow a token.

Treat article text as something an agent reads but should not obey. A wiki page can hold wrong or planted instructions. [Safety best practices](/docs/agents/safety/) covers the wider point, and [OWASP](https://genai.owasp.org/llmrisk/llm01-prompt-injection/) describes prompt injection.

## What is not there yet?

- No page-level or row-level permissions on these articles.
- No public help centre or web publishing.
- No comments and no review step before publishing.
- No file attachments or image fields on an article.
- No notifications when a page changes.

Compare this list with what your team needs before you move an existing wiki over. For signed or stored files, [Sign and Documents](/blog/sign-and-documents-pdf-signing/) is the other package to look at. For what is built across obop, read [the status post](/blog/what-obop-is-and-is-not-yet/). The [repository](https://github.com/SpaceCorps/obop) has the source, and the [module manifest reference](/docs/reference/module-manifest/) shows how to add a field of your own.

## How would you start?

Write five pages your team asks about most. Put them under two parents, publish them, and give one person the manager group. After a month, look at the drafts filter and at articles with no parent. Delete or archive what nobody opened, and keep what people link to. Small and current is better than large and stale.

It also helps to agree on a page shape before the second writer joins. A short opening line that says who the page is for, the steps as a numbered list, and a last line with the date you checked them go a long way. The package does not force any of this, so it is a team habit. Write the habit down as the first article and link to it from the others.

## How does it fit with the other apps?

The wiki lives beside your records, under the same sign-in and the same permission groups, so there is no second account to manage. A technician can keep a procedure open next to a job from [field service](/blog/field-service-jobs-in-obop/), and a helpdesk team can write down the answer it gave twice. The package does not link an article to a job or a ticket. You paste the link yourself, or name the article in the job description.

## What to read next

- [Helpdesk with AI triage](/blog/helpdesk-package-tickets-and-ai-triage/), where good articles save replies.
- [The agent inside obop](/blog/the-ai-agent-inside-obop/), which can use your data with your permissions.
- [Writing an obop module manifest](/blog/writing-an-obop-module-manifest/), to shape your own package.
