---
title: "Projects and timesheets in obop: track tasks, hours and billing"
description: "How to track projects and hours in obop: tasks and milestones, a weekly timesheet grid, approval, and turning approved billable time into a draft invoice."
date: "2026-12-25"
author: "obop"
---

To track projects and timesheets in obop you use two packages: Projects holds the work, and Timesheets holds the hours spent on it. This post shows how to set up a project, log a week, get hours approved and turn billable time into a draft invoice. Both packages are marked beta: Projects is version 0.6.2 and Timesheets 0.5.0.

## How are projects organised?

The [projects.toml](https://github.com/SpaceCorps/obop/blob/main/src/packages/projects.toml) package has three models. A **project** has a name, a code, a manager, start and deadline dates, a budget, a customer, an hourly rate and a state of planned, active or done. A **milestone** is a checkpoint that is pending, reached or missed. A **task** has a title, assignee, priority, due date, estimate in minutes and a state.

A project shows its progress as the share of tasks that are done, not counting cancelled ones, and the sum of their estimates. It is a count of tasks, not a measure of effort. A one-hour task counts as much as a two-day task.

Tasks move from to do to in progress to done with named actions. You can also complete a task straight from to do, reopen a done one, or cancel one that was never started. A task can only pick milestones of its own project, and you cannot add a task to a project that is done.

<figure>
<img src="/blog/projects-and-timesheets-in-obop/tasks.png" alt="Real screenshot of the task board on a local build with sample data: columns for to do, in progress and done, with estimates and due dates on each card." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of a sample project on a kanban board.</figcaption>
</figure>

The board is a [kanban](https://en.wikipedia.org/wiki/Kanban_board) view, and lists and calendars are available too. See [apps and modules](/docs/concepts/apps-and-modules/) for how one package file produces these screens.

## How do you install both packages?

Timesheets depends on Projects, so installing it brings both:

```bash
obop modules install-from timesheets
```

This adds permission groups for each. The [CLI reference](/docs/reference/cli/) lists the module commands, and [getting started](/docs/getting-started/) shows how to run obop on your own machine.

## How do you log time?

A time entry belongs to one task, one worker and one day, with a number of minutes, a billable flag and a description. An entry can be at most 1,440 minutes. The default worker is you, the default day is today, and a new entry is billable unless you switch that off. The package also has a field for internal cost rate, which only the cost viewer group may see.

Entries open on a week grid: one line per task, a column per day, and hours typed into the cells. **Submit week** sends the drafts of the week for approval. See the [timesheets.toml](https://github.com/SpaceCorps/obop/blob/main/src/packages/timesheets.toml) file for every field. A general explanation of what a [timesheet](https://en.wikipedia.org/wiki/Timesheet) is for is on Wikipedia.

<figure>
<img src="/blog/projects-and-timesheets-in-obop/week-grid.png" alt="Real screenshot of the week grid on a local build: tasks as rows, Monday to Sunday as columns, hours in cells and a Submit week button." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of a sample week with three tasks.</figcaption>
</figure>

There is no timer in these packages. You type the time.

## Who sees and approves hours?

A worker sees and edits only their own entries. A timesheet manager sees all of them. This rule is set in the package, not left to the screen. [Permission groups](/docs/concepts/permission-groups/) explains how groups work.

An entry is draft, submitted or approved. Approve and reject need `timesheets.manager` and are approval actions. Reject sends the entry back to draft. A submitted or approved entry cannot be changed. You take a submitted entry back with Withdraw, and a manager reopens an approved one to correct it, which leaves an invoice that already bills it as it is. An AI agent can draft entries and submit them, but it can only propose an approval, a rejection or a reopening, and a person decides. That is the pattern in [how agents propose and people approve](/blog/how-obop-agents-propose-and-people-approve/) and the [approvals documentation](/docs/agents/approvals/).

The worker and assignee names are personal data, and the classes on those fields mean agents read them masked. [Data classes and masking](/docs/concepts/data-classes-and-masking/) and [the masking post](/blog/masking-personal-data-from-ai-agents/) have the details. Time records about people fall under the [GDPR](https://gdpr-info.eu/) if you operate in the EU, so tell your staff what you record.

## How does billing time work?

Approving an entry does not bill it. Billing is a separate step, and it needs the Invoicing app as well. On a project, **Bill time** asks for a customer, an hourly rate and a period, then shows a preview. The customer and rate come from the project unless you change them.

<figure>
<img src="/blog/projects-and-timesheets-in-obop/bill-time.png" alt="Real screenshot of the Bill time dialog on a local build: customer, hourly rate, period, one line per task and a total for three approved entries." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of the preview for sample hours at an invented rate.</figcaption>
</figure>

The command takes the billable, approved entries of one project that no earlier run has billed. It makes one invoice line per entry or per task, and each entry is billed only once. If billable entries in the period are not approved yet, it refuses and writes nothing, so have them submitted and approved first, or take Billable off them.

The invoice is a draft. It has no VAT, due date or issue date of its own until you complete and post it, as in [the invoicing app](/blog/invoicing-app-gapless-numbers/). Crediting a time-billed invoice frees its entries for billing again. An agent may only dry-run the command. The logic is in [time_billing.rs](https://github.com/SpaceCorps/obop/blob/main/src/crates/modules/obop-finance/src/time_billing.rs).

The same command works from the command line:

```bash
obop call time_billing create_invoice project=FIT-1 from=2026-12-01 to=2026-12-31 dry_run=true
```

It is also available over [REST](/docs/agents/rest/) and [MCP](/docs/agents/mcp/), as described in [one command, three doors](/blog/one-command-three-doors-cli-rest-mcp/). Charging for hours spent is often called [time and materials](https://en.wikipedia.org/wiki/Time_and_materials) pricing. For a look at the same idea in another product, the video [Entering Billable Time (Timesheets) in QuickBooks Online](https://www.youtube.com/watch?v=C3PPWYB-mDM), by AbsolutePro on YouTube, shows the steps there. It is not about obop.

## Which filters help a lead each week?

The task list has filters for open and overdue tasks. Time entries have a Mine filter and a To approve filter, and the screen offers both a week view and the usual list, calendar and report views. A lead can start on Monday with the overdue tasks, then open To approve and go through last week's entries. Submit week only moves drafts, so entries already submitted or approved are left as they are.

The project page shows progress, milestones and open tasks together, which is enough for a short status meeting. Treat the progress figure with care, since it counts tasks. If you want it to reflect effort, keep tasks of a similar size, or read the estimate total next to it. Budget is stored on the project for reference, and nothing warns you when the hours approach it.

## What is not there yet?

- No task dependencies or Gantt chart.
- No [time tracking](https://en.wikipedia.org/wiki/Time-tracking_software) timer or automatic capture.
- No reminders for missing timesheets, and submitting notifies nobody by itself.
- No comparison of actual hours with the budget on the project record.
- No resource calendar, holidays or capacity planning.

The [services specification](https://github.com/SpaceCorps/obop/blob/main/docs/spec/services.md) designs several of these and places the full version after obop's 1.0. It is a plan, not a release promise. The [roadmap](/roadmap/) and [the status post](/blog/what-obop-is-and-is-not-yet/) say what exists.

## How would you start on a real project?

Create the project with a customer and hourly rate, add two or three milestones and then the tasks with estimates. Give each team member `timesheets.user` and one lead `timesheets.manager`. Log one week, submit it, approve it and run the billing preview before you create any invoice. Compare the total with your own calculation the first time.

## What to read next

- [The invoicing app](/blog/invoicing-app-gapless-numbers/), where the draft goes next.
- [Helpdesk with AI triage](/blog/helpdesk-package-tickets-and-ai-triage/), another services package.
- [Writing an obop module manifest](/blog/writing-an-obop-module-manifest/), to add your own fields.
