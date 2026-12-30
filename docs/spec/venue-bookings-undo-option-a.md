# Venue Bookings: no-show and undo actions (PROPOSED)

> Status: PROPOSED. Date: 2026-12-29, updated 2026-12-29. Scope: new actions on `venue_bookings_booking` in `packages/venue_bookings.toml`, amending the spec in `docs/spec/venue-bookings.md`. Nothing here is ruled; only `docs/DECISIONS.md` is binding.

## Why

A booker needs to record when a performer did not show up. And every status change can be a mistake: a booking marked as played, cancelled or no-show by accident is locked forever today, with no way back. Every action needs an undo.

This is not specific to Venue Bookings — every module with a status flow will need the same pattern.

## How it works

Each undo action **updates the same record**, moving its state back. The record stays locked for field edits (`immutable_when` with `exit_to`): only the undo action is allowed, not changing the performer name or the time. Until record history (D75) is finished, an undo leaves no trace on the booking of what it was before.

## What this amendment adds

One new state option (**`no_show`**) and four new actions on `venue_bookings_booking`:

| Action | From | To | Description |
|---|---|---|---|
| `no_show` | confirmed | no_show | The performer did not show up |
| `undo_no_show` | no_show | confirmed | Undo a no-show |
| `undo_played` | played | confirmed | Undo played |
| `undo_cancel` | cancelled | requested | Undo a cancellation (the booker confirms again if needed) |

A cancelled booking does not store what it was before (requested or confirmed), so `undo_cancel` always goes back to *requested*. The booker confirms again if the booking was confirmed before.

### State flow after the amendment

```mermaid
stateDiagram-v2
    requested --> confirmed: confirm
    confirmed --> played: mark_played
    confirmed --> no_show: no_show
    confirmed --> cancelled: cancel_confirmed
    requested --> cancelled: cancel_requested
    played --> confirmed: undo_played
    no_show --> confirmed: undo_no_show
    cancelled --> requested: undo_cancel
```

### Changes to the package

1. **`state` options** become `["requested", "confirmed", "played", "cancelled", "no_show"]`.
2. **`immutable_when`** becomes `["played", "cancelled", "no_show"]` — field edits are blocked on all three. The undo actions are allowed through `exit_to`:
   ```toml
   exit_to = [
     { to = "confirmed", action = "undo_played" },
     { to = "confirmed", action = "undo_no_show" },
     { to = "requested", action = "undo_cancel" },
   ]
   ```
3. **`ignore_states`** on `no_overlap` becomes `["cancelled", "no_show"]` — a no-show frees the slot.
4. **Guard message** becomes: "A played, cancelled or no-show booking cannot be changed. Use an undo action to revert it."
5. **Version** bumps to `0.4.0`; changelog: "0.4.0: mark a booking as a no-show or undo a no-show, a performance or a cancellation (machine-drafted translations)."

## Stories

**S8. Mark a booking as no-show.** As a booker, I mark a confirmed booking as no-show when the performer did not show up, so that the record shows what happened and the slot is freed.
- Given a *confirmed* booking, when I ask to mark it as no-show, then it is *no_show*.
- Given a booking that is not *confirmed*, then it cannot be marked as no-show.
- Given a *no_show* booking, another booking can take its stage and time (the overlap rule ignores it).
- *Back office:* I am asked "Mark this booking as no-show?" and it runs after yes.
- Checked through: CLI · back office.

**S9. Undo a no-show.** As a booker, I undo a no-show when I marked the wrong booking, so that it goes back to confirmed and the slot is reserved again.
- Given a *no_show* booking, when I ask to undo the no-show, then it is *confirmed*.
- Given a booking that is not *no_show*, then it cannot be undone.
- Given a *no_show* booking whose slot has been taken by another booking, the undo is refused with "The stage is already booked at that time".
- *Back office:* I am asked "Undo no-show? The booking will go back to confirmed." and it runs after yes.
- Checked through: CLI · back office.

**S10. Undo played.** As a booker, I undo played when I marked the wrong booking, so that it goes back to confirmed.
- Given a *played* booking, when I ask to undo played, then it is *confirmed*.
- Given a booking that is not *played*, then it cannot be undone.
- *Back office:* I am asked "Undo played? The booking will go back to confirmed." and it runs after yes.
- Checked through: CLI · back office.

**S11. Undo a cancellation.** As a booker, I undo a cancellation when I cancelled the wrong booking, so that it goes back to requested and I can confirm it again.
- Given a *cancelled* booking, when I ask to undo the cancellation, then it is *requested*.
- Given a booking that is not *cancelled*, then it cannot be un-cancelled.
- Given a *cancelled* booking whose slot has been taken by another booking, the undo is refused with "The stage is already booked at that time".
- *Back office:* I am asked "Undo cancellation? The booking will go back to requested." and it runs after yes.
- Checked through: CLI · back office.

## How the stories are tested

Same pattern as S1–S7: Dispatcher tests with `Surface::Mcp` and `Surface::Rest` and a `Principal` per role. One criterion = one test.

## Done when

- The four new actions pass `obop modules check --catalog --complete`.
- S8 through S11 each have passing module tests.
- Labels for the six bundled languages are added.
- The Bocket app can call the new actions through the REST API.
