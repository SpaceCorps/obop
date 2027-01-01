---
title: "Appointment booking in obop: resources, slots and clashes"
description: "Appointment booking in obop: bookable rooms and people, capacity, free time slots, the double booking rule, status flow and what is not built yet."
date: "2026-12-28"
author: "obop"
---

Appointment booking software has one job it must not get wrong: the same room or person cannot be promised twice. This post shows how the obop Appointments package books resources, how it shows free times, how it refuses clashes and where it stops. There is no public booking page yet, so this is a tool for your own staff.

## What does the Appointments package contain?

The package is [appointments.toml](https://github.com/SpaceCorps/obop/blob/main/src/packages/appointments.toml), version 0.4.0, marked beta. It depends on the base [contacts](/blog/contacts-and-products-base/) and has two models. A resource is something you can book: a person, a room or equipment. An appointment holds a title, a resource, a day, a start and an end, an attendee name, optional email, phone and notes, and a status.

```bash
obop modules install-from appointments
```

It registers the groups `appointments.user`, who reads and writes appointments, and `appointments.manager`, who also manages resources. The [apps and modules page](/docs/concepts/apps-and-modules/) explains installation.

## How do you set up a bookable resource?

Give the resource a name and a kind. Capacity is optional and says how many bookings it can serve at once. Leave it empty for a meeting room or a consultant, so only one booking fits at a time. Set it to eight for a group class. An inactive resource cannot be picked for new bookings.

<figure>
<img src="/blog/appointments-booking-in-obop/resources.png" alt="Real screenshot of the resource list on a local build with sample data: a meeting room without a capacity and a studio with capacity eight." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of two invented resources.</figcaption>
</figure>

One point to get right: capacity counts overlapping appointment records, not people. An appointment has one attendee name. If a booking stands for a group of three, it still takes one of the places.

## How do you book a time?

Choose what the appointment is and who is coming, then the resource, the day and the time. You can also pick a contact record, and its name and email address are copied in. The form then shows the free half-hour slots of that resource on that day, from 08:00 to 18:00, wider if a booking lies outside those hours. A free slot fills in the start and end. Booked times are struck through, and on today's date past slots cannot be chosen.

<figure>
<img src="/blog/appointments-booking-in-obop/free-times.png" alt="Real screenshot of the new appointment form on a local build with sample data, showing fourteen free half-hour slots for a meeting room with the booked times struck through." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of the free times in the booking form.</figcaption>
</figure>

The logic is small and readable in [slots.ts](https://github.com/SpaceCorps/obop/blob/main/src/web/apps/backoffice/src/apps/appointments/slots.ts). The slot picker is a helper in the back office. The rule that protects you is on the server.

## How are double bookings prevented?

The server refuses an appointment that overlaps others on the same resource and day beyond its capacity. Cancelled and no-show appointments do not count. Bookings that only touch, one ending at 10:00 and the next starting at 10:00, are fine. The refusal reads "The resource is already booked at that time: pick another time or another resource". It holds for the back office, the CLI, the REST API and agents alike. A [capacity test](https://github.com/SpaceCorps/obop/blob/main/src/crates/obop/tests/workflows/appointments_capacity_tests.rs) checks that a resource for two takes two overlapping bookings and not three.

The server also refuses an end that is not after the start, and an attendee email that is not an email address. Databases can enforce overlap rules too, with [range types](https://www.postgresql.org/docs/current/rangetypes.html). The video [Use Range to make sure your reservations don't overlap in Postgres!](https://www.youtube.com/watch?v=eG_9lZrrbEY) by Supabase on YouTube shows that technique. It is a different method from obop's package rule and does not describe obop.

## What is the status flow?

An appointment is scheduled, confirmed, done, cancelled or no-show:

- **confirm** moves scheduled to confirmed.
- **complete** marks a confirmed appointment as held.
- **cancel** works from scheduled or confirmed, after a question.
- **mark_no_show** records that a confirmed attendee [did not come](https://en.wikipedia.org/wiki/No-show).

Done, cancelled and no-show records cannot be changed. Book a new appointment instead. That keeps the history honest when you later count how often people missed a time.

<figure>
<img src="/blog/appointments-booking-in-obop/calendar.png" alt="Real screenshot of the appointment calendar week view on a local build with sample data, with coloured bookings for a meeting room and a studio." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of the week calendar, coloured by resource.</figcaption>
</figure>

The list opens as a calendar coloured by resource, with quick filters for today and coming up, and a report of resources against status. See the [design system post](/blog/obop-design-system-and-ui-rules/) for how these screens are generated from the package.

## Can an AI agent book appointments?

Yes, through [MCP](/docs/agents/mcp/), [REST](/docs/reference/rest-api/) or the CLI, within its token scopes. The package marks none of its own actions as needing approval, so an agent with `appointments.user` can create, confirm and cancel bookings by itself. Deleting a record always needs a person, as the [approvals page](/docs/agents/approvals/) lists. If you want a person to confirm every booking, do not give the agent that group, or tell it to stop at scheduled and check what it did.

Attendee name, email and phone are personal data. An agent sees them as [masking tokens](/docs/agents/masking/), so it can match and pass them on without reading them. The title and notes fields are not classed as personal data, so keep names and health details out of them. That matters for clinics and therapists in particular. Read [agent safety](/docs/agents/safety/) first.

## What does a worked example look like?

The screenshots use two invented resources. Meeting room 2 has no capacity set, and the studio takes eight. On one day the room holds a project kickoff from 09:00 to 10:00, a review from 11:00 to 12:30 and a short call at 14:00. A further booking from 09:30 to 10:30 is refused, because it runs into the kickoff. The studio has a class from 10:00 to 11:00, which does not clash with anything in the room, since the rule looks at one resource at a time.

That last point matters if a person and a room are both scarce. An appointment names one resource. If a treatment needs both a therapist and a room, the package cannot check the two together. You would have to make two appointments, one for each, and keep them in step by hand. Decide which of the two runs out first, and book that one, unless you are prepared to maintain both.

## What is not built?

- No public booking page where customers pick a slot themselves.
- No email or text reminders defined in the package.
- No deposits or payment.
- No calendar sync with outside services and no [iCalendar](https://datatracker.ietf.org/doc/html/rfc5545) export from the package.
- No opening hours, buffers, recurring appointments or round-robin between staff.
- An appointment has a day and two times, so it cannot cross midnight.

The [services specification](https://github.com/SpaceCorps/obop/blob/main/docs/spec/services.md) designs appointment types, buffers, a booking page and reminders. Those are plans in a draft document, not features you get today. Check the [roadmap](/roadmap/). If you need to book performers into rooms, the separate [venue bookings package](https://github.com/SpaceCorps/obop/blob/main/src/packages/venue_bookings.toml) is closer to that job.

## How would you start?

Add your rooms or staff as resources. Book a week of real appointments from the form, and try to book a clash on purpose so you see the refusal. Confirm the ones that are agreed. At the end of the week, mark what was held and what was missed, then look at the report. If the calendar matches what happened, move the rest over. If you host it yourself, read the [self-hosting post](/blog/self-hosting-obop-docker-postgresql/) first.

## What to read next

- [Field service jobs](/blog/field-service-jobs-in-obop/).
- [Projects and timesheets](/blog/projects-and-timesheets-in-obop/).
- [The CRM pipeline](/blog/crm-pipeline-leads/).
- [What obop is and is not yet](/blog/what-obop-is-and-is-not-yet/).
