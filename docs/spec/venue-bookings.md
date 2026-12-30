# Venue Bookings: a declarative package for booking performers on stages (PROPOSED)

> Status: PROPOSED. Date: 2026-11-23, updated 2026-11-30. Scope: one declarative package in `packages/venue_bookings.toml`. Nothing here is ruled; only `docs/DECISIONS.md` is binding.

## Why

A venue's booker arranges performers through scattered messages and a shared calendar, so double bookings, forgotten details and "was this confirmed?" happen. Venue Bookings gives the booker one place to book a performer on a stage and follow each booking from request to played, mainly by asking an AI assistant in a chat, and also in the web back office.

This is an assumption we have not tested yet: there is no real venue behind it.

## Goals

1. **For the booker:** one place to book performers on the venue's stages, where nothing is booked twice and every booking has a clear status, from request to played.
2. **Agentic first:** the booker can do everything by asking an assistant in a chat; the back office covers the same with a few clicks.
3. **For obop:** a small, complete package in the core repository that shows how a module is built, and findings that make it easier for the next person (as GitHub issues).

## User story

> As a **venue's booker**, I want to ask my assistant to book a performer on a stage for a date and a time, tell me what is booked and what is still open, and move each booking from requested to confirmed to played, so that nothing is booked twice and nothing is forgotten.

The user is the booker. Setting up the venue's stages is a small side task for a manager (S1); a manager always holds both `venue_bookings.manager` and `venue_bookings.booker` (groups are flat in obop, so one does not imply the other). Performers do not sign in to the MVP.

**Agentic first.** The main way to work is a chat client (for example Claude) connected to obop through MCP: the booker asks in plain words and the assistant calls obop's commands. The same commands are also reachable through the `obop` CLI, the REST API and the back office, and obop enforces the same rules on all of them, so a refusal in chat is the same refusal as in the web UI. Agents are the main users; the back office covers what a person needs, such as approving or a glance at the calendar. obop's rule is that every command also gets a UI before the first stable release, and obop generates it for a package anyway.

## What the booker can do (MVP)

1. Add or choose the venue's **stages** (for example Main room, Terrace), each with a name and whether it is in use.
2. Create or update a **booking**: stage, performer name and contact details, date, start and end time, notes.
3. Ask **what is booked** (today, coming up, still requested), or see it in a **calendar** and a list in the back office, with quick filters for *Today*, *Coming up* and *Requested*.
4. Move a booking through its **status**: *requested → confirmed → played*, or *cancelled*. Marking a booking as played is meant for after its date has passed.
5. Get a **refusal** when a booking overlaps another one on the same stage, or ends before or at its start.

## Not in the MVP

- A performer's **fee and its currency**: planned for a later version (see the appendix).
- **Bookings that cross midnight:** a set from 23:00 to 02:00 must be booked as two bookings (one per day), because `start_minute` and `end_minute` are on one `day` and the no-overlap rule keys on `[stage, day]`.
- Performer accounts and sign-in, contracts and signatures, invoices and payments to performers, riders and technical needs, a public programme or ticketing, recurring events, several venues.
- Each could come later, and several could reuse existing obop modules (Sign, Invoicing, Website).

## Where it lives, how it is hosted and served

- **Repository:** in the core repository under `packages/`, bundled into every `obop` binary (like the other 24 packages in `packages/`). Whether a venue-booking vertical belongs in the bundled catalogue or in `packages/contrib/` (the precedent is `payroll_se`) is a catalogue decision for the owner. Developed in my fork and contributed by a pull request against `main`. Apache-2.0.
- **Hosting:** none of its own. It runs inside any obop instance (self-hosted, local demo or the sandbox), like every bundled package.
- **Serving:** it is installed from Customize → Modules (the marketplace) with one click, or from the CLI, and it appears as an app in the launcher. A chat client reaches it through the instance's MCP connection.

## How it is built

**A new declarative package:** one file that describes the data, the rules and the status flow, with no Rust code. obop reads it and provides the chat (MCP), CLI, API and back office for it, so all four come at no extra cost. It is modelled on the bundled Appointments package, which already has what the MVP needs: bookable resources, bookings with a day and a start and end time, a calendar, a status flow, no double booking and records that are frozen once done.

Why not just use Appointments? Its words are about appointments and attendees and it has no performer. A separate package lets the booker see "stage", "performer" and "played", has room for a fee later, and it is small enough to learn how obop modules work.

Why not Rust? Nothing in the MVP needs it, and a package installs and updates with one click.

The technical sketch is in the appendix.

## Stories

The user story above, split into stories that can each be checked on their own. Each story is told from the chat (the booker asks the assistant); criteria that only concern the web UI are marked *Back office*. Two roles: the **booker** and the **manager**, who manages the stages and always holds both groups.

**How the stories are tested.** The acceptance criteria are the test plan. Each story is first tried by hand through the **CLI** (it shows what the server enforces), then the **back office**. Then it is automated as a **module test**: one test per criterion that installs the package on its own and calls its commands as a booker, a manager and an agent, run by `cargo test` and CI (the pattern of the Appointments package's tests). The module test calls the Dispatcher with `Surface::Mcp` and `Surface::Rest` and a `Principal` per role; this covers the refusals and the masking of contacts for an agent. The package also joins the test that runs every action of every bundled package in and out of order.

**Every story, for agents.** The assistant must pick the right command without help: the commands and their descriptions use clear, conventional words (*stage*, *booking*, *performer*, *confirm*, *played*, *cancel*), and each description says in one short sentence what the command does.

**S1. Manage stages.** As a manager, I ask my assistant to add the venue's stages and take one out of use, so that bookers only book stages that exist.
- Given I am a manager, when I ask to add a stage named *Main room*, then it is active and appears in the stage list.
- Given a stage without a name, when it is saved, then it is refused and the assistant tells me why.
- Given I am a booker but not a manager, then I can see the stages but not add or change one.
- Checked through: CLI · back office.

**S2. Book a performer.** As a booker, I ask my assistant "Book DJ PiPi on Main room on 12 December, 21:00 to 23:00", so that the slot is reserved.
- Given an active stage, when the booking is saved with stage, performer name, day and start and end time, then it is *requested* and the assistant tells me so.
- Given I leave out the day, then it is today.
- Given no stage or no performer name, when it is saved, then it is refused and the assistant says what is missing.
- Given an inactive stage, then it cannot be booked: `ref_filter` refuses it on every surface (CLI, MCP, REST and the back office picker).
- The performer's email and phone are optional and are personal data: the assistant sees them masked, as stand-in tokens, and the booker sees them in the back office.
- The performer's name (`class = "none"`) reaches the AI model in clear so the assistant can say who is booked. A performer who is a person is a data subject; the name is not masked because the booker needs to refer to them by name in chat.
- Checked through: CLI · back office.

**S3. See what is booked.** As a booker, I ask my assistant what is booked, so that I see at a glance what is booked and what is still open.
- When I ask "What is booked today?", "What is coming up?" (from today on, not cancelled) or "What is still requested?", then the assistant lists only those bookings, with stage, day, start, end, performer and status, ordered by day and start.
- *Back office:* the app opens on the calendar, with each booking on its day and coloured by stage; the list shows the same columns in the same order; the quick filters *Today*, *Coming up* and *Requested* each show only those bookings.
- Checked through: CLI · back office.

**S4. Confirm a booking.** As a booker, I ask my assistant to confirm a requested booking, so that everyone knows it will happen.
- Given a *requested* booking, when I ask to confirm it, then it is *confirmed*.
- Given a booking that is not *requested*, then it cannot be confirmed and the assistant tells me why.
- The status only moves along the actions: editing the field or dragging a card runs the matching action (D48), and a move with no action is refused.
- Checked through: CLI · back office.

**S5. Mark a booking as played.** As a booker, I ask my assistant to mark a confirmed booking as played after the gig, so that the record shows what happened.
- Given a *confirmed* booking, when I ask to mark it as played, then it is *played*.
- Given a booking that is not *confirmed*, then it cannot be marked as played.
- *Back office:* I am asked "Mark this booking as played? Undo this action before editing the booking." and it runs after yes. In chat obop does not make the assistant ask first.
- In the MVP it is not refused before the booking's day (see *For a later version*, 2).
- Checked through: CLI · back office.

**S6. Cancel a booking.** As a booker, I ask my assistant to cancel a booking that will not happen, so that its slot is free again.
- Given a *requested* or a *confirmed* booking, when I ask to cancel it, then it is *cancelled* (for a confirmed one, see *For a later version*, 1).
- *Back office:* I am asked to confirm and it runs after yes. In chat obop does not make the assistant ask first.
- Given a cancelled booking, then another booking can take its stage and time.
- Checked through: CLI · back office.

**S7. Refused bookings.** As a booker, I want obop to refuse a booking that cannot be right, so that nothing is booked twice and nothing is lost by mistake.
- Given a booking on *Main room* on a day from 20:00 to 22:00, when I ask for another booking on *Main room* that day from 21:00 to 23:00, then it is refused with "The stage is already booked at that time".
- Given the same booking, a booking from 22:00 to 23:00 (back to back) is accepted, and so is one on another stage or another day at 21:00.
- Given a booking whose end time equals or precedes its start time, when it is saved, then it is refused with "The booking ends before it starts".
- Given a *played*, *cancelled* or *no_show* booking, when I ask to change it, then it is refused: "A played, cancelled or no-show booking cannot be changed. Use an undo action to revert it."
- Each refusal is the same in chat, through the CLI and REST, and in the back office.
- Checked through: CLI · REST · back office.

## For a later version

Five items are not in the MVP. Each is to be decided before a later version changes it:

1. **Cancelling a confirmed booking.** MVP: allowed, because a confirmed gig can still fall through. Later: decide whether only *requested → cancelled* is allowed, or whether cancelling a confirmed booking needs something more (a reason, a manager).
2. **Marking a booking as played before its day.** MVP: not refused. Deferred. An action check can compare a date with today since D88's amendment of 2026-12-23 (`now()`); K45 covers date bounds on fields. Revisit with a real venue.
3. **A booking on a day in the past.** MVP: allowed (catching up on a past gig, fixing a date). Later: refuse or warn for a new booking before today, once obop can compare a date with today (the same core change as 2).
4. **Performer contacts in chat.** Keep them masked. The booker reads them in the back office, and the assistant can still pass a token on (D40 restores it on write). Opening contacts to chat is a policy for the whole core, not a per-package choice. Revisit when a venue tries the app.
5. **Played behind confirm.** Keep it. Adding `requested → played` later is additive; removing an action is a breaking change. A catch-up booking is create, confirm and played in one request to the assistant.

## Risks

- **Chat with the real Claude apps is not tried yet.** obop's MCP sign-in for chat clients is built but has not been run against the real Claude apps. The MVP is checked with a local MCP connection; trying the real apps may find work in obop's core.

## Done when

- The package passes obop's install checks, in English and the six bundled languages (seven label documents).
- On a local instance, a booker can add a stage, book a performer, see what is booked and is refused a double booking on the same stage: through the CLI and in the back office.
- Every acceptance criterion of S1 to S7 has a passing module test, run by `cargo test` and CI.
- Each story's parent issue is closed, and every finding has its own linked sub-issue.

## Appendix: technical sketch

Details may change during the build.

| Model | Fields |
|---|---|
| `venue_bookings_stage` | name, active |
| `venue_bookings_booking` | stage_id (ref), performer_name, performer_email, performer_phone (personal data), day, start_minute, end_minute, notes, state |

- File: `packages/venue_bookings.toml`.
- State: `requested → confirmed → played`, and `requested → cancelled` (`cancel_requested`: cancel a booking that is still requested) or `confirmed → cancelled` (`cancel_confirmed`: cancel a booking that was already confirmed). `confirmed → no_show` (`no_show`: mark as no-show). Played, cancelled and no-show bookings cannot be changed. Undo actions: `undo_played` (played → confirmed), `undo_cancel` (cancelled → requested), `undo_no_show` (no_show → confirmed). `mark_played`, `no_show`, both cancel actions and all undo actions carry a `ui.confirm` question, shown by the back office only.
- Rule: a booking must end after its start (`end_minute > start_minute`); zero-length bookings are not allowed.
- Rule: no two bookings on one stage at overlapping times (`no_overlap` on `[start, end)`); cancelled and no-show bookings don't count.
- Limitation: a booking that crosses midnight (for example 23:00 to 02:00) cannot be booked as one booking. Book it as two bookings, one per day. A future version may lift this.
- Names may not be empty (`min_length = 1` on the stage name and `performer_name`).
- Groups: `venue_bookings.booker` (creates and changes bookings) and `venue_bookings.manager` (manages stages). A manager always holds both groups.
- Masking: `performer_email` and `performer_phone` are `personal_data`, shown to agents (MCP, agent tokens) as mask tokens (D40). The performer's name reaches the AI model in clear (`class = "none"`) so the assistant can refer to them by name; a performer who is a person is a data subject.
- Fee and currency (later, not in the MVP): a `fee` money field shown in a `currency` text field (`currency_from`); obop checks the code against ISO 4217, offers a picker and defaults it to the instance's currency (`$instance.currency`). obop has no exchange rates, so a report that adds up fees in several currencies would mix them.
- Translations: English first; the six bundled languages (de, fr, pl, fi, sv, es) as machine-drafted labels, as the other packages do (seven label documents in total).
- Install check: `obop modules check --catalog --complete`.
- Module test: a file like `crates/obop/tests/workflows/appointments_capacity_tests.rs` (for example `venue_bookings_tests.rs`), calling the Dispatcher with `Surface::Mcp` and `Surface::Rest` and a `Principal` per role. Once the package is bundled, the shared `bundled_packages` walk in `crates/obop/src/main.rs` needs the line `("venue_bookings_booking", "played")` in `FINAL_STATE`.
