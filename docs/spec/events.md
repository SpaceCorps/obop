# Events: events of any kind, their programme and the attendee list (PROPOSED)

> Status: PROPOSED. Date: 2026-12-01. Scope: one declarative package, `packages/events.toml`, and a question for the owner on how one package may add to another package's model. Nothing here is ruled; only `docs/DECISIONS.md` is binding.

## Why

A venue, a school, a company or a club runs events: a concert, a lecture, a two-day conference, a club night, a wedding. Each one has a name, a time, a programme (who is on, where and when) and a list of people who are expected. Today that lives in several places: messages, a shared calendar, a spreadsheet for the list and a printout at the door. So the door does not know who is on the list, a person is listed twice, a speaker or a performer is not on the programme, and nobody can say afterwards how many came.

Events gives one record per event that holds its programme and its attendee list, so the organiser, the door and the people on the programme work from the same event.

## Goals

1. **For the organiser:** one place per event for its kind, its time, its programme and its attendee list.
2. **For the door:** find a person on the list, check them in, and see how many have arrived.
3. **Agentic first:** every command is reachable by asking an assistant in a chat, through the CLI, the REST API and the back office (OR-4, D80).
4. **For obop:** a worked example of the limits of a declarative package, and a clear question for the owner on adding to another package's model (section *Module inheritance*).

## User stories

> As an **event manager**, I want to create an event of any kind, put its programme together and keep its attendee list, so that everyone works from the same event.

> As a **door person**, I want to find an attendee on the event's list and check them in, so that only listed people get in and I know how many have arrived.

| Role | Group | Does |
|---|---|---|
| Event manager | `events.manager` | Manages categories and spaces; creates and changes events, their programme and the attendee list |
| Door | `events.door` | Reads events and their attendee lists, checks attendees in |

Groups are flat in obop: a manager who also works the door holds both groups. Attendees and the people on the programme do not sign in.

**Agentic first.** As in [venue-bookings.md](venue-bookings.md) (pull request SpaceCorps/obop#210): the main way to work is a chat client connected to obop through MCP; the same commands are in the CLI, REST and the back office, and every refusal is the same on all of them.

## Phases

The long-term idea is an event tool built in small steps. Only phase 1 is proposed for building now.

| Phase | What | Needs | Status |
|---|---|---|---|
| 1 | Categories, spaces, events, programme, attendee list, check-in | X1 only | Proposed for building |
| 2 | Link a programme item to a performer booking ([venue-bookings.md](venue-bookings.md)); staff shifts (reusing `planning`); a public event page and sign-up (D50); ticket types with a quota | A bridge package with a link model | Proposed, not built |
| 3 | Paid tickets (reusing the shop's checkout and payments) | A link to `ecommerce` and its payments | Idea only |
| Out | Emails and reminders, a QR scanner app, several organisers with payouts | X3, or not a fit: obop runs one business, not a marketplace of organisers | Not planned |

## What phase 1 does (MVP)

1. Keep the **categories** of events (concert, lecture, conference, club night…) as data the manager can add to.
2. Keep the **spaces** where things happen (Hall A, Main stage, Room 2).
3. Create or update an **event**: name, category, start and end (date and time), notes. An event may cross midnight (23:00 to 05:00) or last several days.
4. Move an event through its **status**: *draft → announced → done*, or *cancelled*. A done or cancelled event, its programme and its attendee list can no longer be changed.
5. Build the event's **programme**: items with a title, who presents it (a speaker, a performer, a host), a space, a start and an end, listed by start time. Two items cannot use one space at the same time.
6. Keep the event's **attendee list**: a name, how many people the entry covers (party size, at least 1), optional contact details and a note.
7. **Check in** an attendee at the door, and see on the event how many people are expected and how many have arrived.

## Not in the MVP

- Everything in phases 2 and 3.
- A **capacity limit** ("at most 200 people"): `no_overlap.capacity` counts overlapping records of one key, not `party_size`; no mechanism exists today. Deferred. A refusal of a programme item that falls **outside its event's time**: parent paths are not built (D88). Deferred.
- Undoing a check-in, recurring events, events in several venues, sending anything to attendees.

## Where it lives, how it is hosted and served

- **Repository:** the core repository under `packages/`, developed in the author's fork and contributed by a pull request against `main`. Apache-2.0. It belongs in the bundled catalogue (general-purpose, no country tie; reviewer answer to open question 1).
- **Hosting:** none of its own. It runs inside any obop instance (self-hosted, local demo or the sandbox).
- **Serving:** installed from Customize → Modules or the CLI; it appears as an app in the launcher, and a chat client reaches it through the instance's MCP connection.

## How it is built

**One declarative (X1) package:** one TOML file that describes the data, the rules and the status flows, with no Rust code. obop generates MCP, CLI, REST and the back office from it (D41, D45, D80).

**Why not Rust?** Nothing in phase 1 needs code, and a package installs and updates with one click.

**Why not Appointments or Venue Bookings?** Appointments books a resource for a person; it has no event with a programme and a list. Venue Bookings is the booker's process for performers (request, confirm, played, later a fee); a lecture or a wedding does not need it. Events stays independent of both, and phase 2 links them.

### Kinds of events are data, not models

A concert and a lecture are the same record shape: an event with a category. The category is a model the manager fills (`events_category`), not a fixed list and not one model per kind.

- A venue adds "Jazz brunch" without a new package version.
- The assistant sees one set of commands (`events_event.create`), not one per kind.

The name is `category`, not "type": in obop an *event type* is the PascalCase name of a system event such as `SaleOrderConfirmed` (CONVENTIONS 3.1, GLOSSARY). For the same reason the programme's parts are *items*, not *sessions* (a POS or a login session).

### Time

The event and its programme items use `datetime` start and end fields, so an item may cross midnight and an event may last several days. Venue Bookings uses a `day` and two minute numbers and cannot cross midnight; the two packages differ on purpose, and the phase 2 link must convert between them.

### What a package can and cannot say today

| Rule | How | State |
|---|---|---|
| An event or an item ends after it starts | `[[model.rule]]` comparing two `datetime` fields | **Confirmed.** An instant compares with an instant (D88, expression language). |
| Two items cannot use one space at the same time | `[model.no_overlap]` with `key = ["space_id"]`, `start` and `end` as `datetime`, and `state_field = "event_state"` with `ignore_states = ["cancelled"]`: each item carries the status of its event, so a cancelled event gives its spaces back | **Confirmed.** `no_overlap` takes number, date or datetime. |
| A done or cancelled event, its programme and its attendees are frozen | `[model.guard]` on the event; `children_of = "event_id"` on items and attendees | **Built.** `obop-commands/src/engine/frozen.rs`. The freeze covers the event, its programme and its attendee list. |
| Expected and arrived people on the event | Computed fields: `sum(events_attendee.party_size where state != "cancelled")`. The full model name is required because `events_attendee` does not start with the parent's name `events_event`. | **Confirmed.** A computed sum over a child model with a `where` clause is expressible in X1. |
| A party size of at least 1 | `[[model.rule]]` on the attendee | Built (D88 first slice). |
| An item falls inside its event's time | A rule that reads the parent record | **Not built** (D88: parent paths are not built). Deferred. |
| At most N people on an event | `no_overlap.capacity` counts overlapping records of one key, not `party_size` | **Not possible today.** Deferred. |

## Module inheritance

### The concrete case

In phase 2 the organiser wants a programme item to show the performer booking behind it ([venue-bookings.md](venue-bookings.md)). That connects two packages without changing either: a bridge package, `events_venue_bookings`, depends on both and holds one link model, `events_venue_bookings_link` (programme item ↔ booking).

- **Works today:** refs and dependencies only, in X1; no core change and no new decision.
- **Keeps D27:** neither package learns about the other; only the bridge points at both.
- **Cost:** one more model, and one more step for the user: the item does not show the booking on its own form.

### Background

obop has no model inheritance between modules, on purpose. D27 (BINDING, a one-way door) lists "`_inherit` glue" as rejected because Odoo's auto-installed bridges become "gravity wells" (`account` has 398 transitive dependents). The glossary states: "No model inheritance between modules." Integration goes through, in order: port calls, transactional events, extension points and durable events (D27), and refs between models. CONVENTIONS 2.1 already reserves a spelling for a column one module adds to another's model, `<module_id>__<field>`, but a declarative package cannot add one today.

Phase 1 needs none of this.

### Question for the owner

- Is a link model in a bridge package the way obop wants packages to connect their data, or should a package one day be able to add fields to another package's model?

## Spikes

**SP-001. What a declarative package can check today.** Answered by code review (reviewer, 2026-12-01) before the build. Findings are recorded in the table *What a package can and cannot say today* above. The spike as a time-boxed investigation is no longer needed.

## Stories

Each story is written from the chat (the user asks the assistant); criteria that only concern the web UI are marked *Back office*. Each story has at most five acceptance criteria and each criterion is one test (see *How the stories are tested*).

**E1. Manage categories.** (xavidiaz/obop#10) As a manager, I ask my assistant to add the categories of events we run, so that every event has a kind.
- Given I am a manager, when I add a category named *Lecture*, then it is active and appears in the category list.
- Given a category without a name, when it is saved, then it is refused and the assistant says why.
- Given I take a category out of use, then new events cannot pick it, and events that already have it keep it.
- Given I am door staff, then I can see the categories but not add or change one.

**E2. Manage spaces.** (xavidiaz/obop#11) As a manager, I ask my assistant to add the spaces of the venue, so that the programme says where each item happens.
- Given I am a manager, when I add a space named *Hall A*, then it is active and appears in the space list.
- Given a space without a name, when it is saved, then it is refused.
- Given a space taken out of use, then new programme items cannot pick it.

**E3. Create an event.** (xavidiaz/obop#12) As a manager, I ask "Create a lecture called *Rust for beginners* on 14 January from 18:00 to 20:00", so that the event exists.
- Given an active category, when the event is saved with a name, a category, a start and an end, then it is *draft*.
- Given an event that ends at or before its start, when it is saved, then it is refused with "The event ends before it starts".
- Given an event from 23:00 to 05:00 the next day, or from 9 May 09:00 to 10 May 17:00, then it is accepted.
- Given no name or no category, then it is refused and the assistant says what is missing.

**E4. Announce, finish or cancel an event.** (xavidiaz/obop#13) As a manager, I move an event through its status, so that everyone knows whether it is on.
- Given a *draft* event, when I announce it, then it is *announced*.
- Given an *announced* event that has started, when I mark it as done, then it is *done*. *Back office:* I am asked to confirm first, and the question says that the event, its programme and its attendee list can no longer be changed.
- Given an *announced* event that has not started yet, when I mark it as done, then it is refused: "The event has not started yet." *Back office:* the button is greyed out and says from when it is possible.
- Given a *draft* or *announced* event, when I cancel it, then it is *cancelled*. *Back office:* I am asked to confirm first.
- Given a *done* or *cancelled* event, when I change it, its programme or its attendee list, then it is refused: "A done or cancelled event cannot be changed." The programme and the attendee list are frozen through `children_of`.

**E5. Build the programme.** (xavidiaz/obop#14) As a manager, I ask "Add a talk *Why Rust* by Anna Berg in Hall A from 18:00 to 18:45", so that the programme says who is on, where and when.
- Given an event, when I add an item with a title, a presenter, a space, a start and an end, then it appears on the event's programme.
- When I ask "What is on the programme?", then the items are listed by start, with title, presenter, space, start and end.
- Given an item in Hall A from 18:00 to 18:45, when I add another in Hall A from 18:30 to 19:00, then it is refused with "The space is already in use at that time"; one from 18:45 (back to back) or in another space is accepted. A *cancelled* event's items no longer hold their space (its items are kept as they were).
- Given an item that ends at or before its start, then it is refused.

**E6. Keep the attendee list.** (xavidiaz/obop#15) As a manager, I ask "Put Lisa Ek plus two on the list", so that the door knows who is expected.
- Given an event, when I add an attendee with a name and a party size of 3, then the entry is *expected* and the event's expected people go up by 3.
- Given a party size of 0 or less, then it is refused.
- Given an *expected* attendee, when I cancel the entry, then it is *cancelled* and no longer counts as expected.
- The name and the contact details are personal data: the assistant sees them masked (D40) and the manager and the door see them in the back office. The door person needs to search by name to check someone in; since the name is masked for agents, check-in by name works in the back office but not in chat. This is the right line: an attendee is a private person.

**E7. Check in at the door.** (xavidiaz/obop#16) As a door person, I check in an attendee who arrives, so that only listed people get in.
- Given an *expected* attendee, when I check them in, then they are *checked_in* and the event's arrived people go up by their party size.
- Given a *checked_in* or *cancelled* attendee, when I check them in, then it is refused: "This attendee is already checked in or was cancelled."
- *Back office:* the event's attendee list can be searched by name and opens on the *expected* attendees.
- Given I am door staff, then I cannot add, change or cancel attendees — only check them in.
- Note: a done or cancelled event freezes its attendees through `children_of`; no test should attempt a check-in on a done event (E4 covers that refusal).

**E8. See arrivals.** (xavidiaz/obop#17) As a manager or a door person, I ask "How many have arrived?", so that I know how full the event is.
- When I ask, then the assistant answers with the expected and the arrived people of the event.
- *Back office:* the event shows expected and arrived people, and the list of events shows them as columns.

## How the stories are tested

As in [venue-bookings.md](venue-bookings.md): each story is first tried by hand through the CLI, then in the back office, and then automated as a **module test** that installs the package on its own and calls its commands through the Dispatcher with `Surface::Mcp` and `Surface::Rest` and a `Principal` per role (manager, door, agent). One acceptance criterion is one test, named with the story id (`e5_overlapping_items_in_one_space_are_refused`). The tests run in `cargo test` and CI with obop's existing gates (format, lint, tests). The package also joins the test that runs every action of every bundled package.

## For a later version

1. **Undo a check-in** (a person checked in by mistake): an action `checked_in → expected` for the manager.
2. **Capacity** and **an item inside its event's time**: deferred; capacity needs a new mechanism, parent paths need D88 work.
3. **Attendee names in chat:** keep them masked (answered; the right line).
4. **A no-show state** after the event, for counts afterwards.
5. **Phase 2:** the link to Venue Bookings, staff shifts, a public page and sign-up, ticket types.

## Risks

- **Chat with the real Claude apps is not tried yet** (as in venue-bookings): obop's MCP sign-in for chat clients has not been run against them.
- **D77 and D88 are Proposed.** The guard and the model rules are built but not ratified; if the owner changes them, the package follows.

## Open questions
1. **Catalogue:** answered: bundled in `packages/` (general-purpose, no country tie).
2. **Attendee names in chat:** answered: masked as personal data (the right line; an attendee is a private person). The door checks in from the back office.
3. **Inheritance:** a link model in a bridge package is the D27 way (refs and dependencies, no cross-package field injection). Whether a package should one day add fields to another's model remains for the owner.
4. **Package id:** answered: keep `events`. Module ids, groups (`events.door`) and models (`events_event`) do not collide with PascalCase event types or the outbox.

## Done when

- The package passes obop's install checks, in English and the six bundled languages (seven label documents).
- On a local instance, a manager can create a category, a space and an event, build its programme and its attendee list, and a door person can check attendees in: through the CLI and in the back office.
- Every acceptance criterion of E1 to E8 has a passing module test, run by `cargo test` and CI.
- SP-001 findings are recorded in this document (see *What a package can and cannot say today*).

## Appendix: technical sketch

Details may change during the build.

| Model | Fields |
|---|---|
| `events_category` | name, description, active |
| `events_space` | name, active |
| `events_event` | name, category_id (ref), starts_at, ends_at (`datetime`), notes, state; computed expected_people, arrived_people |
| `events_programme_item` | event_id (ref), title, presenter_name, space_id (ref), starts_at, ends_at (`datetime`), notes |
| `events_attendee` | event_id (ref), name, email, phone (personal data), party_size (number, default 1), note, state |

- File: `packages/events.toml`, `requires_core` at the 0.2 patch that has D88's rules and no-overlap.
- Event state: `draft → announced → done`; `draft → cancelled` and `announced → cancelled` (`cancel_draft`, `cancel_announced`). `[model.guard] immutable_when = ["done", "cancelled"]`. `mark_done` and both cancel actions carry a `ui.confirm` question.
- Programme item and attendee: `[model.guard] children_of = "event_id"` (built; `obop-commands/src/engine/frozen.rs`).
- Attendee state: `expected → checked_in` (`check_in`, group `events.door`), `expected → cancelled` (`cancel`, group `events.manager`); `checked_in` and `cancelled` are frozen.
- Rules: `ends_after_start` on the event and the item (datetime comparison confirmed); `party_size_positive` on the attendee; `[model.no_overlap]` on the item with `key = ["space_id"]`, `start = "starts_at"`, `end = "ends_at"` (datetime confirmed), `state_field = "event_state"`, `ignore_states = ["cancelled"]`. `event_state` is a read-only copy of the event's status: filled when the item is made and set on every item by `announce`, `mark_done` and both cancel actions.
- Computed: `expected_people` is `sum(events_attendee.party_size where state != "cancelled")`; `arrived_people` is `sum(events_attendee.party_size where state == "checked_in")`. The full model name `events_attendee` is required (the child name does not start with the parent's `events_event`).
- `ref_filter` keeps inactive categories and spaces out of new records.
- Masking: attendee name, email and phone are `personal_data`, masked for agents (D40). `presenter_name` is class `none`, as a performer's name in venue-bookings: it is on a programme and the assistant needs it.
- Groups: `events.manager` (write on every model) and `events.door` (read events, programme and attendees; the `check_in` action).
- Translations: English first; de, fr, pl, fi, sv, es as machine-drafted labels.
- Install check: `obop modules check --catalog --complete`.
- Module test: `crates/obop/tests/workflows/events_tests.rs` (name to match the existing pattern), and the line `("events_event", "done")` in the shared walk of bundled packages.
