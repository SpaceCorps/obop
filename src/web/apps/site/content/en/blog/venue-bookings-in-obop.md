---
title: "Venue booking software in obop: stages, slots and no double booking"
description: "Venue booking in obop: stages, performers, a calendar, a status flow and a server rule that refuses double bookings. What it does and does not do."
date: "2026-12-30"
author: "obop"
---

Venue booking software has one job above all others: two acts must not get the same stage at the same time. The obop Venue Bookings package records stages and bookings, follows each booking from request to played, and refuses an overlap on the server. This post shows how it works, what an assistant can do with it, and where it stops.

## What is in the package?

The package is one file, [venue_bookings.toml](https://github.com/SpaceCorps/obop/blob/main/src/packages/venue_bookings.toml), version 0.4.0, marked experimental. It has two models. A stage has a name and an active flag. A booking has a stage, a performer name, an optional email and phone, a day, a start time, an end time, notes and a status. There is no custom code behind it: the [module manifest](/docs/reference/module-manifest/) describes the data, the rules and the actions, and obop builds the screens and commands from that.

Install it from the Marketplace under Customize, or from the command line:

```bash
obop modules install-from venue_bookings
```

Two permission groups come with it. A booker reads stages and creates and changes bookings. A manager adds and changes stages. obop groups are flat, so a manager who also books needs both. See [permission groups](/docs/concepts/permission-groups/) for how that works.

The design is written down in the [venue bookings specification](https://github.com/SpaceCorps/obop/blob/main/docs/spec/venue-bookings.md). It is marked proposed, and it says plainly that the need behind it is an assumption not yet tested with a real venue. Read it with the package file beside it, because the package has moved on since parts of the text were written.

<figure>
<img src="/blog/venue-bookings-in-obop/stages.png" alt="Real screenshot of the stage list on a local build with sample data: two stages, Main room and Terrace." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of two invented stages. An inactive stage cannot be picked for a new booking.</figcaption>
</figure>

## How does a booking move from request to played?

A booking has five states: requested, confirmed, played, cancelled and no-show. You confirm a requested booking. After the gig you mark a confirmed booking as played, or as a no-show if the performer did not turn up. A requested or confirmed booking can be cancelled.

Played, cancelled and no-show bookings are locked. To change one, you first undo the state. Undoing played or no-show returns the booking to confirmed. Undoing a cancellation returns it to requested. The status only moves along these actions, so a card dragged on the board runs the matching action or is refused. The general pattern is described in [workflows and approvals](/docs/concepts/workflows-and-approvals/).

None of these actions needs an approval. The back office asks before marking as played or cancelling, but that question belongs to the screen. A command sent from a script or an assistant runs at once.

## How is double booking prevented?

The package declares a no-overlap rule keyed on stage and day. Two bookings on the same stage and day may not share time. Cancelled and no-show bookings do not count, so their slot is free again. Back-to-back slots are fine: one booking can start at the minute another ends.

In a local test with invented data, a second booking on Main room from 20:00 to 21:40, while another act had 19:00 to 21:00, was refused with "The stage is already booked at that time: pick another time or another stage". A booking that ended before it started was refused too. Both refusals came from the server over the [REST API](/docs/reference/rest-api/), so the same answer reaches a script, an assistant or a person.

<figure>
<img src="/blog/venue-bookings-in-obop/calendar.png" alt="Real screenshot of the weekly booking calendar on a local build with sample data, coloured by stage." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of the calendar view, coloured by stage. All names are invented.</figcaption>
</figure>

The check-then-book race is the usual reason booking systems fail, and the video [How Booking Sites Prevent Double Bookings](https://www.youtube.com/watch?v=fKI7qO0mS18) by Coder Hero on YouTube explains the general idea. It is not about obop. For background, see the Wikipedia article on a [race condition](https://en.wikipedia.org/wiki/Race_condition).

## What does the booker see each day?

The app opens on a calendar, coloured by stage. A list, a board, a pivot and a graph show the same records. Three quick filters matter most. Today shows the day's bookings. Coming up shows everything from today on that is not cancelled. Requested shows what still needs an answer. A report groups bookings by stage and status.

<figure>
<img src="/blog/venue-bookings-in-obop/coming-up.png" alt="Real screenshot of the Coming up list on a local build with sample data: four bookings with stage, day, start time and status." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of the Coming up filter. The cancelled booking is left out.</figcaption>
</figure>

A practical routine is short. Each morning open Requested and confirm or decline. Each evening open Today. After a show, mark it played or no-show, so that the record stays true. You can export the list as CSV if a promoter or accountant wants it.

## What can an AI assistant do with it?

The same commands work in the back office, over REST, over [MCP](/docs/agents/mcp/) and from the CLI. You can ask an assistant to book a slot, list what is coming up or confirm a request. To create a booking over REST:

```bash
curl -s -X POST http://127.0.0.1:8080/api/venue_bookings_booking/create \
  -H "Authorization: Bearer $TOKEN" -H 'content-type: application/json' \
  -d '{"stage_id":"<stage id>","performer_name":"Sample Quartet",
       "day":"2027-01-15","start_minute":1140,"end_minute":1260,
       "state":"requested"}'
```

Times are minutes after midnight, so 1140 is 19:00. Dates follow [ISO 8601](https://en.wikipedia.org/wiki/ISO_8601).

Performer email and phone are marked as personal data. A test [agent token](/docs/agents/tokens/) with the booker group read them only as stand-in tokens, while the performer's name arrived in clear. That is deliberate: the assistant needs a name to talk about a booking. If a performer is a private person, their name reaches the AI model you connect. Read [masking personal data](/docs/agents/masking/) before you decide.

The specification also notes that chat sign-in for obop has not been run against the real Claude apps. Test your own client before you rely on it.

## What is missing?

- No fees, contracts, invoices or payments to performers.
- No bookings across midnight. A set from 23:00 to 02:00 is two bookings.
- No recurring events and no public programme or ticketing.
- No performer sign-in and no automatic emails to performers.
- No refusal of a booking in the past, or of marking a future gig as played.

The package is small on purpose. For client appointments with attendees, look at [appointments booking](/blog/appointments-booking-in-obop/). For public events with registrations, see [events and registrations](/blog/events-and-registrations-in-obop/). Translations of the screens are machine drafts, so check them in your language. The [roadmap](/roadmap/) says what is planned across obop.

If you keep performer contacts, keep only what you need and remove what you no longer need. That follows the [data protection principles](https://gdpr-info.eu/art-5-gdpr/) of the GDPR. obop does not decide your retention periods.

## Is it right for your venue?

It suits a room or two where one person, or a small team, arranges acts and wants one calendar that cannot be double booked. It does not suit a venue that needs contracts, ticket sales or settlement. You can try it on your own machine with [getting started](/docs/getting-started/), or [self-host it](/blog/self-hosting-obop-docker-postgresql/) with PostgreSQL. The source is in the [obop repository](https://github.com/SpaceCorps/obop) under the AGPL.

## What to read next

- [Appointments booking in obop](/blog/appointments-booking-in-obop/).
- [Events and registrations](/blog/events-and-registrations-in-obop/).
- [How agents propose and people approve](/blog/how-obop-agents-propose-and-people-approve/).
- [What obop is and is not yet](/blog/what-obop-is-and-is-not-yet/).
