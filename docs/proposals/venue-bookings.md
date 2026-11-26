# Proposal: Venue Bookings

Author: Javier Diaz · Status: approved by Mikael, 2026-11-26 · 2026-11-23

## Why

A venue's booker arranges performers through scattered messages and a shared calendar, so double bookings, forgotten details and "was this confirmed?" happen. Venue Bookings gives the booker one place to see the venue's stages and dates and to book a performer into a slot, with a clear status from request to played.

This is an assumption we have not tested yet: there is no real venue behind it. Following the plan for the internship, we build the MVP first and then look for a first venue to try it.

## User story

> As a **venue's booker**, I want to book a performer on a stage for a date and a time, see at a glance what is booked and what is still open, and move each booking from requested to confirmed to played, so that nothing is booked twice and nothing is forgotten.

One user only: the booker. Performers do not sign in to the MVP.

## Stories

The user story above, split into stories that can each be checked on their own. The acceptance criteria are the test plan: tried through the CLI first (what the server enforces), then by hand in the back office, then in the e2e test. Two groups: the **booker** (`venue_bookings.booker`) and the **manager** (`venue_bookings.manager`), who manages the stages and can also be a booker.

**S1. Manage stages.** As a manager, I want to add the venue's stages and take one out of use, so that bookers only book stages that exist.
- Given I am a manager, when I add a stage named *Main room*, then it is active and appears in the stage list.
- Given a stage without a name, when I save it, then it is refused.
- Given I am a booker but not a manager, then I can see the stages but not add or change one.

**S2. Book a performer.** As a booker, I want to book a performer on a stage for a date and a start and end time, so that the slot is reserved.
- Given an active stage, when I save a booking with stage, performer name, day and start and end time, then it is saved as *requested*.
- Given I leave out the day, then it is today.
- Given no stage or no performer name, when I save, then it is refused.
- Given an inactive stage, then it is not offered for a booking.
- The performer's email and phone are optional and are personal data: an agent sees them masked.

**S3. See what is booked.** As a booker, I want to see the bookings in a calendar and a list, so that I see at a glance what is booked and what is still open.
- The app opens on the calendar, with each booking on its day and coloured by stage.
- The list shows stage, day, start, end, performer and status, ordered by day and start.
- The quick filters *Today*, *Coming up* (from today on, not cancelled) and *Requested* each show only those bookings.

**S4. Confirm a booking.** As a booker, I want to confirm a requested booking, so that everyone knows it will happen.
- Given a *requested* booking, when I confirm it, then it is *confirmed*.
- Given a booking that is not *requested*, then it cannot be confirmed.
- The status cannot be changed by editing the field or by dragging a card: only through the actions.

**S5. Mark a booking as played.** As a booker, I want to mark a confirmed booking as played after the gig, so that the record shows what happened.
- Given a *confirmed* booking, when I mark it as played, then I am asked "Mark this booking as played?" and, after yes, it is *played*.
- Given a booking that is not *confirmed*, then it cannot be marked as played.
- In the MVP it is not refused before the booking's day (see *For a later version*, 2).

**S6. Cancel a booking.** As a booker, I want to cancel a booking that will not happen, so that its slot is free again.
- Given a *requested* or a *confirmed* booking, when I cancel it, then I am asked to confirm and, after yes, it is *cancelled* (for a confirmed one, see *For a later version*, 1).
- Given a cancelled booking, then another booking can take its stage and time.

**S7. Refused bookings.** As a booker, I want obop to refuse a booking that cannot be right, so that nothing is booked twice and nothing is lost by mistake.
- Given a booking on *Main room* on a day from 20:00 to 22:00, when I save another booking on *Main room* that day from 21:00 to 23:00, then it is refused with "The stage is already booked at that time".
- Given the same booking, a booking from 22:00 to 23:00 (back to back) is accepted, and so is one on another stage or another day at 21:00.
- Given a booking that ends before it starts, when I save it, then it is refused with "The booking ends before it starts".
- Given a *played* or *cancelled* booking, when I try to change it, then it is refused: "A played or cancelled booking cannot be changed. Book a new one instead."
- Each refusal is the same through the CLI, REST and MCP as in the back office.

## For a later version

Three questions are not settled for the MVP. The MVP keeps the behaviour of the draft package, and each is to be decided with Mikael before a later version changes it:

1. **Cancelling a confirmed booking.** MVP: allowed (`cancel_confirmed`), because a confirmed gig can still fall through. Later: decide whether only *requested → cancelled* is allowed, or whether cancelling a confirmed booking needs something more (a reason, a manager).
2. **Marking a booking as played before its day.** MVP: not refused; the question "Mark this booking as played?" is the only check. Later: refuse it before the booking's day, if the expression language can compare `day` with today in an action's check (to be found out then).
3. **A booking on a day in the past.** MVP: allowed (catching up on a past gig, fixing a date). Later: refuse or warn for a new booking before today, once obop can compare a date with today (`docs/ISSUES.md` K45; `now()` in model rules, D88).

## What the booker can do (MVP)

1. Add or choose the venue's **stages** (for example Main room, Terrace), each with a name and whether it is in use.
2. Create or update a **booking**: stage, performer name and contact details, date, start and end time, notes.
3. See the bookings in a **calendar** (the default view) and in a list, with quick filters for *Coming up* and *Requested*.
4. Move a booking through its **status**: *requested → confirmed → played*, or *cancelled*. Marking a booking as played asks for confirmation and is meant for after its date has passed.
5. Get a **refusal** when a booking overlaps another one on the same stage, or ends before it starts.

The booker does all of this from the web UI, and an agent can do the same through the CLI, REST or MCP/Connector. obop generates those for every package, so this costs nothing extra.

## Not in the MVP

- A performer's **fee and its currency**: planned for a later version (see the note under the sketch).
- Performer accounts and sign-in, contracts and signatures, invoices and payments to performers, riders and technical needs, a public programme or ticketing, recurring events, several venues.
- Each could come later, and several could reuse existing obop modules (Sign, Invoicing, Website).

## How it is built

**A new declarative package**, `packages/venue_bookings.toml`: one TOML file with no Rust code. It is modelled on the bundled `appointments` package, which already has everything the MVP needs: resources, bookings with a day and a start and end time, a calendar view, actions for a status flow, no double booking (`no_overlap`) and frozen records once a booking is done.

Why not just use `appointments`? Its words are about appointments and attendees and it has no performer. A separate package lets the booker see "stage", "performer" and "played", has room for a fee later, and it is small enough to learn how obop modules work.

Why not Rust? Nothing in the MVP needs it, and a package installs and updates with one click.

Sketch (details may change during the build):

| Model | Fields |
|---|---|
| `venue_bookings_stage` | name, active |
| `venue_bookings_booking` | stage_id (ref), performer_name, performer_email, performer_phone (personal data), day, start_minute, end_minute, notes, state |

- State: `requested → confirmed → played`, and `requested → cancelled` or `confirmed → cancelled` (see *For a later version*, 1). Played and cancelled bookings cannot be changed. *Played* asks "Mark this booking as played?" before it runs; in the MVP it is not refused before the booking's date (see *For a later version*, 2).
- Rule: a booking ends on or after its start.
- Fee and currency (later, not in the MVP): a `fee` money field shown in a `currency` text field (`currency_from`); obop checks the code against ISO 4217, offers a picker and defaults it to the instance's currency (`$instance.currency`). obop has no exchange rates, so a report that adds up fees in several currencies would mix them.
- Rule: no two bookings on one stage at overlapping times; cancelled bookings don't count.
- Groups: `venue_bookings.booker` (creates and changes bookings) and `venue_bookings.manager` (manages stages).
- Translations: English first; the six bundled languages (de, fr, pl, fi, sv, es) as machine-drafted labels, as the other packages do.

## Where it lives, how it is hosted and served

- **Repository:** in the core repository (`packages/`), developed in my fork and contributed by a pull request against `main`. It is Apache-2.0 like the rest of obop.
- **Hosting:** none of its own. It runs inside any obop instance (self-hosted, local demo or the sandbox), like every bundled package.
- **Serving:** it is installed from Customize → Modules (the marketplace) with one click, or with `obop modules install`, and it appears as an app in the launcher.

## Done when

- `obop modules check --catalog --complete` passes for the package and its labels.
- On a local instance, a booker can add a stage, book a performer, see the booking in the calendar and is refused a double booking on the same stage.
- The same steps work through the CLI.
- An e2e test covers that flow.
