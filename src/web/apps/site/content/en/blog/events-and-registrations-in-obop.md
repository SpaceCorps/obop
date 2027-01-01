---
title: "Event management in obop: programme, attendees and check-in"
description: "Event management in obop: events, programme items, attendee lists, door check-in, arrival counts, what AI agents see and what is missing for ticket sales."
date: "2026-12-28"
author: "obop"
---

Simple event management needs one place for the programme and the guest list, so the organiser and the person at the door look at the same thing. This post shows what the obop Events package records, how check-in works and what it does not do. It does not sell tickets or take online sign-ups: you add the attendees yourself.

## What does the Events package hold?

The package is [events.toml](https://github.com/SpaceCorps/obop/blob/main/src/packages/events.toml), version 0.2.2, marked experimental. It has five models: categories, spaces, events, programme items and attendees. Categories and spaces are data you add, so a lecture, a concert and a club night are the same kind of record with a different category. It needs no custom code.

```bash
obop modules install-from events
```

The groups are `events.manager`, who creates and changes everything, and `events.door`, who reads and checks people in. The package tests give a manager both groups, so do the same. See [permission groups](/docs/concepts/permission-groups/).

The design is written down in the [events specification](https://github.com/SpaceCorps/obop/blob/main/docs/spec/events.md). That document is marked proposed, so where it and the package differ, the package is what you run.

## How do you plan an event?

An event has a name, a category, a start, an end and notes. It may cross midnight or last several days. It starts as a draft, can be announced, and is then marked done. A draft or announced event can also be cancelled. Done and cancelled events, their programmes and their attendee lists are frozen.

Announcing, one small step in [event planning](https://en.wikipedia.org/wiki/Event_planning), is a status change only. The package publishes no web page and sends no message.

## How does the programme work?

A programme item has a title, a presenter name, a space, a start and an end. Two items cannot use one space at the same time; the server refuses with "The space is already in use at that time". Items that follow each other back to back are fine, and cancelling an event frees its spaces.

<figure>
<img src="/blog/events-and-registrations-in-obop/programme.png" alt="Real screenshot of the programme item list on a local build with sample data: three items of an open evening with presenter and space." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of a three-item programme with invented presenters.</figcaption>
</figure>

One limit: the package does not check that an item falls inside the event's own start and end. Read your programme once before you announce. If you are new to running a programme, the video [What Is a Run of Show?](https://www.youtube.com/watch?v=Jw2X-DuWkc0) by Runsheet on YouTube explains the general idea of a timed plan. It is made by another product and is not about obop.

## How does check-in at the door work?

Each attendee entry has a name, optional email, phone and note, and a party size of at least one. One entry can cover a family or a group. An entry starts as expected. At the door, `check_in` marks it checked in, and it works only once. The manager can `cancel` an expected entry.

<figure>
<img src="/blog/events-and-registrations-in-obop/attendees.png" alt="Real screenshot of the attendee list on a local build with sample data: four invented attendees with party size, two checked in and two expected." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of the attendee list during check-in.</figcaption>
</figure>

The check-in call is the same over REST as in the back office:

```bash
curl -s -X POST http://127.0.0.1:8080/api/events_attendee/check_in \
  -H "Authorization: Bearer $TOKEN" -H 'content-type: application/json' \
  -d '{"id":"<attendee id>"}'
```

The event adds up the numbers for you. Expected people is the sum of party sizes of all entries that are not cancelled, checked in or not. Arrived people is the sum for those checked in. In the example, four entries make seven expected people, and two checked-in entries make five arrivals.

<figure>
<img src="/blog/events-and-registrations-in-obop/arrivals.png" alt="Real screenshot of an announced event on a local build with sample data, showing seven expected people and five arrived people." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of the arrival counts on the event record.</figcaption>
</figure>

There is no undo for a check-in in the package, so look at the name before you press. There is also no QR code scanner: you find the person in the list.

## What can an AI agent do?

An agent with the right groups can create events, add programme items and attendees, and answer how many have arrived, over [MCP](/docs/agents/mcp/), [REST](/docs/reference/rest-api/) or the CLI. None of the package's own actions need approval, so an agent holding `events.manager` could announce or cancel an event by itself. Cancelling is final here. Give an agent only the groups it needs, and see [agent safety](/docs/agents/safety/). Deleting records does need a person, as the [approvals page](/docs/agents/approvals/) says.

Attendee names, emails and phone numbers are [personal data](https://gdpr-info.eu/art-4-gdpr/), and agents see them as [masking tokens](/docs/agents/masking/). That means an assistant in a chat cannot reliably find a guest by name, so check-in by name belongs in the back office. Presenter names and notes are not classed as personal data, and an agent reads them as written. The post on [masking personal data](/blog/masking-personal-data-from-ai-agents/) explains the limits.

## What does a worked example look like?

The screenshots use an invented open evening on 14 January 2027, from 17:00 to 20:00 UTC. It has a welcome and a talk in Hall A and a workshop tour in Room 2. Trying to add another item to Hall A during the welcome is refused. The attendee list has four entries: two parties of one, one of two and one of three.

At the door, the person on duty opens the attendee list, filters on expected, searches by name and checks the guest in. Someone holding only `events.door` can do that and can read the programme, but cannot add a guest. So decide before the evening what happens to people who are not on the list: either a manager is nearby to add them, or they are turned away. Also check the time zone shown on the form before you tell guests when to arrive, and remember that the arrival count is only as good as the check-ins. If the door is left unattended for a while, the number will be low, and no other record in the package corrects it.

## What is missing?

- No public event page, sign-up form or self-registration.
- No tickets, ticket types, quotas or payment.
- No capacity limit on an event.
- No emails or reminders.
- No recurring events and no undo of a check-in.
- No link to staff shifts or performer bookings.

The specification puts public sign-up and ticket types in a second phase and paid tickets in a third as an idea. None is built. It lists emails, reminders and a scanner app as not planned. Watch the [roadmap](/roadmap/). If you only need to book a room or a performer, look at the [venue bookings package](https://github.com/SpaceCorps/obop/blob/main/src/packages/venue_bookings.toml).

## Who is this useful for?

A club, a school, a small venue or a company running an open evening can keep a programme and a list without spreadsheets passed around. Collect only the contact details you need, in line with [data minimisation](https://gdpr-info.eu/art-5-gdpr/), and decide how long you keep the list afterwards. A done event is frozen, so settle that before you mark it done. If you take sign-ups through a form elsewhere, you still have to enter or import them.

## How would you start?

Add two categories and your spaces. Create one event, build three programme items, and try to double-book a room to see the refusal. Add a few attendees, announce, and check one in from a phone or laptop at the door. Then compare the arrival count with a head count. Small, honest trials tell you more than a feature list.

## What to read next

- [Projects and timesheets](/blog/projects-and-timesheets-in-obop/).
- [Modules and the free marketplace](/blog/modules-and-marketplace/).
- [One command, three doors](/blog/one-command-three-doors-cli-rest-mcp/).
- [What obop is and is not yet](/blog/what-obop-is-and-is-not-yet/).
