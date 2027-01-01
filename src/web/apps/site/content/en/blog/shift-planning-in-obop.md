---
title: "Shift planning in obop: roles, open shifts and publishing"
description: "Shift planning in obop: the week plan, open shifts, publish and confirm, the overlap check, and why templates and notifications are not there yet."
date: "2026-12-29"
author: "obop"
---

Shift planning is mostly one question asked every week: who works when, and which slots are still empty. This post shows how the obop Planning package answers it, what the server refuses, what publishing does and does not do, and what you still handle yourself.

## What does the Planning package hold?

The package is [planning.toml](https://github.com/SpaceCorps/obop/blob/main/src/packages/planning.toml), version 0.4.1, marked beta. It has three models: roles, shift templates and shifts. It depends on the Human Resources package, because a shift points at an employee record.

```bash
obop modules install-from planning
```

A role is a name such as front desk or electrician, with a note. A shift has a short title, a role, a day, a start, an end, an optional employee and a note. Times are stored as minutes since midnight, so 540 is 09:00, and the back office shows them as clock times. Values outside 0 to 1439 are refused.

A shift with no employee is an open shift. That makes an unfilled slot something you can see and filter, not a gap in your head. For the general idea of a rota, see [schedules at work](https://en.wikipedia.org/wiki/Schedule_%28workplace%29). The video [Free Employee Schedule Templates & Instructions](https://www.youtube.com/watch?v=pKhhPpW4fs4) by FitSmallBusiness on YouTube covers building one in a spreadsheet. It is not about obop, but it shows the problem well.

## What does the week plan show?

The Shifts page opens on a week plan: a row for open shifts, a row for each employee and a column for each day. A click on an empty cell starts a shift for that person and day.

<figure>
<img src="/blog/shift-planning-in-obop/week.png" alt="Real screenshot of the week plan on a local build with sample data: an open shift on Saturday and shifts for two invented employees, marked confirmed, published or not published." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of the week plan for one invented week.</figcaption>
</figure>

The colour and label show the state. The header counts the shifts, the open ones and the ones not yet published. There is also a list view and a calendar, with quick filters for open shifts, not published and coming up.

<figure>
<img src="/blog/shift-planning-in-obop/list.png" alt="Real screenshot of the shift list on a local build with sample data: five shifts with day, start, end and state." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of the same shifts as a list.</figcaption>
</figure>

Quick filters narrow the list when the week view is not what you need. Open shifts shows the slots with nobody assigned. Not published shows what staff have not been told is final. Coming up leaves past days out. A report view counts shifts by employee and role, which helps to see who is carrying the front desk. It counts shifts, not hours, so two short shifts and two long ones look the same there.

## What does the server refuse?

Three checks matter, and I tried each on a local build.

- A shift that ends before it starts, or has no length, is refused.
- An employee cannot have two shifts that overlap on the same day. Shifts that meet at noon are fine.
- A confirmed shift cannot have its day, time or employee changed, and it cannot be deleted. Title, role and note can still change.

To move a confirmed shift, a planner reopens it, which returns it to published, and it is confirmed again. A shift can also be given only to an employee who has not left.

There is a catch with night work. A shift belongs to one day and must end after it starts, so a shift from 22:00 to 06:00 cannot be one record. You need two, one on each day, and the overlap check works day by day. If your team works [shifts around the clock](https://en.wikipedia.org/wiki/Shift_work), test this first.

## What does publishing do?

A shift starts as not published. A planning manager publishes it, and a published shift can be pulled back. The week plan has a Publish week button that runs the publish command once for each unpublished shift in that week.

Publishing is a status change. It sends no message, and it does not hide anything before that: everyone with `planning.user` can read all shifts, published or not. Tell your team where to look and when.

Confirmation also needs care. The description says the employee confirms, but the confirm action has no group of its own, so it falls to `planning.manager`. A user with only `planning.user` cannot run it: in my test the server answered "not found". In practice a manager records the confirmation after hearing from the person. That is a real gap if you expected self-service.

A template stores a name, an optional role and start and end times. No action creates a shift from it. Use templates as a written list of your usual patterns, and type the shifts.

<figure>
<img src="/blog/shift-planning-in-obop/templates.png" alt="Real screenshot of the shift template list on a local build with sample data: one morning template for the front desk from 08:00 to 12:00." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of a shift template. It does not create shifts.</figcaption>
</figure>

Reading shifts needs `planning.user`. Creating and changing them needs `planning.manager`, and so do roles and templates. There is no separate view of "my shifts" for an employee in the package, so someone who can read the plan reads all of it.

## How do you use the API or an agent?

Shifts are records with commands, so a script can create a week from your own list. Over the [REST API](/docs/reference/rest-api/):

```bash
curl -s -X POST http://127.0.0.1:8080/api/planning_shift/create \
  -H "Authorization: Bearer $TOKEN" -H 'content-type: application/json' \
  -d '{"name":"Opening shift","work_date":"2027-01-04",
       "start_minute":480,"end_minute":720,"state":"open"}'
```

Because the overlap rule runs on the server, a script or an agent gets the same refusal as a person, with a message that says why. The package has no approval actions, so an agent holding `planning.manager` can publish or record a confirmation without asking. Consider giving an assistant a narrower role: let it read and report open shifts, and keep publishing with a person. See [agent tokens](/docs/agents/tokens/), [safety](/docs/agents/safety/) and [permission groups](/docs/concepts/permission-groups/). Tools connect over [MCP](/docs/agents/mcp/).

Employee links are personal data. The [masking page](/docs/agents/masking/) describes what agents see, and [data minimisation](https://gdpr-info.eu/art-5-gdpr/) is a sensible rule for notes.

## What is missing?

- No notification or reminder of any kind.
- No self-service confirmation, shift swapping or availability.
- No recurring shifts and no automatic filling.
- No check against approved leave, working hours or rest periods.
- No link to payroll or timesheets.

The last but one matters in the European Union, where the [Working Time Directive](https://eur-lex.europa.eu/eli/dir/2003/88/oj) sets rest rules. obop does not check them, so you must. The [services specification](https://github.com/SpaceCorps/obop/blob/main/docs/spec/services.md) describes a larger planning design, with auto-planning and swaps, for a later wave. It is a plan, not something you can install. Watch the [roadmap](/roadmap/).

## How would you try it?

Add two roles and a few employees. Plan one week, leave one shift open, try to double-book a person and read the refusal. Publish the week, confirm one shift as a manager, then try to change its time. Before using it for real, agree how people learn about their shifts and who records their answer.

A small trial tells you the most. Note which of your real cases do not fit: the night shift, the split shift, the person who can only work mornings. Availability is not recorded, so the last one lives in the planner's head or in the shift notes. If those cases are most of your week, this package is too small for you today. If your week is mostly fixed day shifts with a few open slots, it may be enough.

## What to read next

- [HR employees and leave](/blog/hr-employees-and-leave-in-obop/).
- [Projects and timesheets](/blog/projects-and-timesheets-in-obop/).
- [Appointments and booking](/blog/appointments-booking-in-obop/).
- [One command, three doors](/blog/one-command-three-doors-cli-rest-mcp/).
