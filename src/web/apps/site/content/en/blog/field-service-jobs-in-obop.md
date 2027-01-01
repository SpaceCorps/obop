---
title: "Field service jobs in obop: technicians, visits and sign-off"
description: "How field service works in obop: schedule a job, send a technician, record parts and a customer sign-off, what agents may do and what is not built yet."
date: "2026-12-26"
author: "obop"
---

Field service in obop is one package that keeps track of on-site jobs: who the customer is, where the work is, which technician goes and whether it is done. This post shows how to install it, walk a job from scheduled to done, record parts and a customer sign-off, and where the package stops. It is version 0.3.3 and marked experimental, so try it with sample data first.

## What does a field service job hold?

The [field_service.toml](https://github.com/SpaceCorps/obop/blob/main/src/packages/field_service.toml) file declares two models, a job and the parts used on it. A job has a title, a customer from your contacts, a technician from your employees, a priority of low, normal, high or urgent, and a description of what was reported.

It also has the site: a name, street address, postcode, city, country, and the name and phone number of the person to meet. The schedule is a planned day, a start time and a planned duration in minutes. A work report field takes the technician's notes afterwards.

The package depends on the base, Products and Human Resources packages, so the technician is an employee record and not free text. Offboarded employees cannot be picked. [Contacts and products](/blog/contacts-and-products-base/) explains the shared records that jobs point to.

The idea is the usual one in [field service management](https://en.wikipedia.org/wiki/Field_service_management): plan the visit, do the work, record what happened. If the term is new to you, the video [What Is Field Service Management (FSM)? The Ultimate Guide!](https://www.youtube.com/watch?v=9dRiso3lYbg), by Contractor Plus on YouTube, gives an overview. It is not about obop.

## How do you install it?

One command installs the package and the dependencies it needs:

```bash
obop modules install-from field_service
```

It adds two permission groups, `field_service.user` and `field_service.manager`. You can also install it from the Marketplace tab under Customize, as [getting started](/docs/getting-started/) describes. [Permission groups](/docs/concepts/permission-groups/) explains how to give them to people, and [apps and modules](/docs/concepts/apps-and-modules/) explains how one file becomes screens, commands and API routes.

## How does a job move from scheduled to done?

A job is in one of five states: scheduled, on the way, in progress, done or cancelled. Named actions move it forward. On my way, Start work and Complete job are the buttons a technician sees. Only a job that has not started can be cancelled, and that needs `field_service.manager`.

<figure>
<img src="/blog/field-service-jobs-in-obop/board.png" alt="Real screenshot of the jobs board on a local build with sample data: columns for scheduled, on the way, in progress and done, with priority and date on each card." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of five sample jobs on the board.</figcaption>
</figure>

The package asks for a [kanban](https://en.wikipedia.org/wiki/Kanban_board) board by default, and the same jobs are available as a list, a calendar coloured by technician, and a pivot table of technicians against states. There are quick filters for today and for jobs that are not done.

A done or cancelled job cannot be changed, and neither can its parts. If something was missed, you schedule a follow-up job. That keeps the record of a finished visit stable. [Workflows and approvals](/docs/concepts/workflows-and-approvals/) describes how actions govern a state field.

## What does the technician see on the day?

The app has a My day screen that lists today's jobs in time order with the address, the planned duration and the next step. If your user account is linked to an employee record, it is about your jobs. If it is not, it says so and shows every job of the day. An HR manager makes the link on the employee record.

<figure>
<img src="/blog/field-service-jobs-in-obop/myday.png" alt="Real screenshot of the My day screen on a local build with sample data: two jobs with start time, address, technician and a Get signature button on the one in progress." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of a sample day with one job in progress and one done.</figcaption>
</figure>

This is a web screen. The [mobile host specification](https://github.com/SpaceCorps/obop/blob/main/docs/spec/mobile-host.md) describes a wider phone plan, and [the mileage app post](/blog/obop-mileage-app-gps-trip-tracking/) covers what exists for phones today.

## How do parts and customer sign-off work?

A job has lines for parts used. Each line picks a product and a quantity, with an optional note such as a serial number. The unit price is filled from the product's list price unless you give one. The package records what was used. It does not move stock or create an invoice from those lines. For stock, see [inventory and stock moves](/blog/inventory-and-stock-moves-in-obop/); for billing, see [the invoicing app](/blog/invoicing-app-gapless-numbers/).

You can mark a job as needing a signature. Such a job cannot be completed until both the signer's name and the sign-off day are filled in. In a test on a local build, completing one without them was refused with the message that the customer has to sign off first.

<figure>
<img src="/blog/field-service-jobs-in-obop/sign.png" alt="Real screenshot of the sign-off dialog on a local build: a field for the name of the person signing and a note that signing confirms the work was done that day." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of the sign-off dialog for a sample job.</figcaption>
</figure>

The sign-off records a typed name and a date. It does not capture a drawn signature, and it is not a qualified [electronic signature](https://en.wikipedia.org/wiki/Electronic_signature). If you need documents signed with more evidence, read [Sign and Documents](/blog/sign-and-documents-pdf-signing/).

## What can an AI agent do with jobs?

Every action is a command, so an agent can list jobs and, with `field_service.user`, create or update them through [REST](/docs/agents/rest/), [MCP](/docs/agents/mcp/) or the command line. With a token in `OBOP_TOKEN`, a departure looks like this:

```bash
obop call field_service_job depart id=<job-id>
```

Be careful here. The package does not mark depart, start or complete as needing approval, so an agent that holds the group can run them directly, and a completed job cannot be edited again. Cancel needs the manager group. Deleting a record is always only proposed by an agent. If you do not want agents completing visits, give them a token with narrower [scopes](/blog/obop-agent-tokens-scopes-and-revocation/). The [approval loop](/docs/agents/approvals/) shows what a proposal looks like.

Site address, contact name and phone, technician and signer are classed as personal data, and agents read them masked. A home address is a common site, so this matters. See [data classes and masking](/docs/concepts/data-classes-and-masking/) and the [GDPR](https://gdpr-info.eu/) if you operate in the EU.

## What is not there yet?

- No route planning, travel time or map.
- No capacity planning or conflict warning when two jobs overlap for one technician.
- No equipment register for the customer's site and no warranty check.
- No billing or stock movement from parts used.

The [services specification](https://github.com/SpaceCorps/obop/blob/main/docs/spec/services.md) proposes a wider design, with a job as a task and each visit as a planned shift with a worksheet. It is a proposal that still needs ratification, and the planning part is a plan, not a release. The [roadmap](/roadmap/) and [the status post](/blog/what-obop-is-and-is-not-yet/) say what exists. Company devices your own staff hold are a different package, covered in [the equipment register](/blog/obop-equipment-register/).

## How would you try it on a real team?

Start with one technician and one week. Link each user to an employee record so My day shows the right jobs, create the jobs with a planned day and start, and decide up front which customers must sign. At the end of the week, filter for jobs that are not done and compare the list with what really happened. Write down what you missed, such as travel or materials billing, before you rely on it.

## What to read next

- [Projects and timesheets](/blog/projects-and-timesheets-in-obop/), for tracking hours.
- [Helpdesk with AI triage](/blog/helpdesk-package-tickets-and-ai-triage/), for the requests that lead to visits.
- [Writing an obop module manifest](/blog/writing-an-obop-module-manifest/), to add your own fields.
