# Venue Bookings: no-show and undo actions — option B, undo by reversal record (PROPOSED)

> Status: PROPOSED. Date: 2026-12-29. Scope: new actions on `venue_bookings_booking` in `packages/venue_bookings.toml`, amending the spec in `docs/spec/venue-bookings.md`. Nothing here is ruled; only `docs/DECISIONS.md` is binding.
>
> See also: option A (`docs/spec/venue-bookings-undo-option-a.md`), which updates the same record. Only one option will be accepted; the other is dropped.

## Why

A booker needs to record when a performer did not show up. And every status change can be a mistake: a booking marked as played, cancelled or no-show by accident is locked forever today, with no way back. Every action needs an undo.

This is not specific to Venue Bookings — every module with a status flow will need the same pattern.

## How option B works

Each undo action **creates a new booking** with the same performer, stage, day and times, in the corrected state. The old record stays as-is — played stays played, cancelled stays cancelled. This is the accounting model: a reversal entry instead of erasing the original.

- `immutable_when` stays unchanged — no core change needed.
- The history is built in: the old record *is* the evidence of what happened.
- The new record is a fresh booking that goes through the normal flow.

### Trade-off: needs a native module

A declarative `[[model.action]]` can only update a field on the same record. Creating a new record from an action needs Rust code: a native module with a handler that reads the old booking and creates a new one. This is a bigger implementation scope than option A.

An alternative is a core feature for declarative packages: an action that clones a record into a new one with a changed state ("clone and transition"). That would make option B available to every module without Rust code, but it does not exist today.

## What this amendment adds

One new state option (**`no_show`**) and five new operations on `venue_bookings_booking`:

| Operation | Trigger record state | New record state | Description |
|---|---|---|---|
| `no_show` | confirmed | no_show | The performer did not show up (a regular action, same record) |
| `undo_no_show` | no_show | confirmed | Create a new booking, old one stays no_show |
| `undo_played` | played | confirmed | Create a new booking, old one stays played |
| `undo_cancel_requested` | cancelled | requested | Create a new booking, old one stays cancelled |
| `undo_cancel_confirmed` | cancelled | confirmed | Create a new booking, old one stays cancelled |

The `no_show` action is a regular `[[model.action]]` (same record). The four undo operations are native handlers.

### State flow after the amendment

```mermaid
stateDiagram-v2
    requested --> confirmed: confirm
    confirmed --> played: mark_played
    confirmed --> no_show: no_show
    confirmed --> cancelled: cancel_confirmed
    requested --> cancelled: cancel_requested
    played --> confirmed_copy: undo_played (new record)
    no_show --> confirmed_copy: undo_no_show (new record)
    cancelled --> requested_copy: undo_cancel_requested (new record)
    cancelled --> confirmed_copy: undo_cancel_confirmed (new record)

    state confirmed_copy <<choice>>
    state requested_copy <<choice>>
    confirmed_copy --> confirmed
    requested_copy --> requested
```

### Changes to the package

1. **`state` options** become `["requested", "confirmed", "played", "cancelled", "no_show"]`.
2. **`immutable_when`** stays `["played", "cancelled"]` — unchanged. Add `"no_show"`.
3. **`ignore_states`** on `no_overlap` becomes `["cancelled", "no_show"]` — a no-show frees the slot.
4. **Guard message** adds no_show: "A played, cancelled or no-show booking cannot be changed."
5. **Package type** changes from a declarative package to a **native module** (Rust crate in `crates/modules/`).
6. **Version** bumps to `0.3.0`; changelog adds the new state and the five operations.

## Stories

**S8. Mark a booking as no-show.** As a booker, I mark a confirmed booking as no-show when the performer did not show up, so that the record shows what happened and the slot is freed.
- Given a *confirmed* booking, when I ask to mark it as no-show, then it is *no_show*.
- Given a booking that is not *confirmed*, then it cannot be marked as no-show.
- Given a *no_show* booking, another booking can take its stage and time (the overlap rule ignores it).
- *Back office:* I am asked "Mark this booking as no-show?" and it runs after yes.
- Checked through: CLI · back office.

**S9. Undo a no-show.** As a booker, I undo a no-show when I marked the wrong booking. The old booking stays as no_show and a new booking is created as confirmed.
- Given a *no_show* booking, when I ask to undo the no-show, then a new *confirmed* booking is created with the same stage, performer, day and times.
- The original booking stays *no_show* and is not changed.
- Given a booking that is not *no_show*, then it cannot be undone.
- Checked through: CLI · back office.

**S10. Undo played.** As a booker, I undo played when I marked the wrong booking. The old booking stays as played and a new booking is created as confirmed.
- Given a *played* booking, when I ask to undo played, then a new *confirmed* booking is created with the same stage, performer, day and times.
- The original booking stays *played* and is not changed.
- Given a booking that is not *played*, then it cannot be undone.
- Checked through: CLI · back office.

**S11. Undo a cancelled request.** As a booker, I undo a cancelled request. The old booking stays cancelled and a new booking is created as requested.
- Given a *cancelled* booking that was requested before it was cancelled, when I ask to undo the cancellation, then a new *requested* booking is created with the same stage, performer, day and times.
- The original booking stays *cancelled* and is not changed.
- Given a booking that is not *cancelled*, then it cannot be un-cancelled.
- Checked through: CLI · back office.

**S12. Undo a cancelled confirmation.** As a booker, I undo a cancelled confirmation. The old booking stays cancelled and a new booking is created as confirmed.
- Given a *cancelled* booking that was confirmed before it was cancelled, when I ask to undo the cancellation, then a new *confirmed* booking is created with the same stage, performer, day and times.
- The original booking stays *cancelled* and is not changed.
- Given a booking that is not *cancelled*, then it cannot be un-cancelled.
- Checked through: CLI · back office.

## How the stories are tested

Same pattern as S1–S7: Dispatcher tests with `Surface::Mcp` and `Surface::Rest` and a `Principal` per role. One criterion = one test. The native handlers are tested through the Dispatcher, not by calling Rust functions directly.

## Done when

- The `no_show` action and the four native undo handlers pass the module tests.
- S8 through S12 each have passing module tests.
- Labels for the six bundled languages are added.
- The Bocket app can call the new operations through the REST API.
