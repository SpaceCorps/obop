# Venue Bookings: no-show and undo actions — option A, undo by update (PROPOSED)

> Status: PROPOSED. Date: 2026-12-29. Scope: new actions on `venue_bookings_booking` in `packages/venue_bookings.toml`, amending the spec in `docs/spec/venue-bookings.md`. Nothing here is ruled; only `docs/DECISIONS.md` is binding.
>
> See also: option B (`docs/spec/venue-bookings-undo-option-b.md`), which creates a new record instead of updating. Only one option will be accepted; the other is dropped.

## Why

A booker needs to record when a performer did not show up. And every status change can be a mistake: a booking marked as played, cancelled or no-show by accident is locked forever today, with no way back. Every action needs an undo.

This is not specific to Venue Bookings — every module with a status flow will need the same pattern.

## How option A works

Each undo action **updates the same record**, moving its state back to what it was before. The old state is overwritten. When D75 (record history) ships, every change will be tracked automatically — the accounting trail comes from the core, not the package.

## What this amendment adds

One new state option (**`no_show`**) and five new actions on `venue_bookings_booking`:

| Action | From | To | Description |
|---|---|---|---|
| `no_show` | confirmed | no_show | The performer did not show up |
| `undo_no_show` | no_show | confirmed | Undo a no-show |
| `undo_played` | played | confirmed | Undo played |
| `undo_cancel_requested` | cancelled | requested | Undo a cancelled request |
| `undo_cancel_confirmed` | cancelled | confirmed | Undo a cancelled confirmation |

Every undo action returns the booking to the state it was in before the action it reverses.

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
    cancelled --> requested: undo_cancel_requested
    cancelled --> confirmed: undo_cancel_confirmed
```

### Changes to the package

1. **`state` options** become `["requested", "confirmed", "played", "cancelled", "no_show"]`.
2. **`immutable_when`** becomes `[]` — no state is truly final, every action is reversible.
3. **`ignore_states`** on `no_overlap` becomes `["cancelled", "no_show"]` — a no-show frees the slot.
4. **Guard and guard message** are removed (no immutable states).
5. **Version** bumps to `0.3.0`; changelog adds the new state and the five actions.

### Trade-off: immutable_when

obop's `immutable_when` (D48) blocks *all* writes, including actions. To allow undo actions on played, cancelled and no_show states, all three must be removed from `immutable_when`. This also unlocks field edits on those states (a booker could change the performer name on a played booking). A finer core feature ("fields locked, actions allowed") would solve this for every module. That is a core improvement, not in scope for this package.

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
- *Back office:* I am asked "Undo no-show? The booking will go back to confirmed." and it runs after yes.
- Checked through: CLI · back office.

**S10. Undo played.** As a booker, I undo played when I marked the wrong booking, so that it goes back to confirmed.
- Given a *played* booking, when I ask to undo played, then it is *confirmed*.
- Given a booking that is not *played*, then it cannot be undone.
- *Back office:* I am asked "Undo played? The booking will go back to confirmed." and it runs after yes.
- Checked through: CLI · back office.

**S11. Undo a cancelled request.** As a booker, I undo a cancelled request when I cancelled the wrong booking, so that it goes back to requested.
- Given a *cancelled* booking that was requested before it was cancelled, when I ask to undo the cancellation, then it is *requested*.
- Given a booking that is not *cancelled*, then it cannot be un-cancelled.
- *Back office:* I am asked "Undo cancellation? The booking will go back to requested." and it runs after yes.
- Checked through: CLI · back office.

**S12. Undo a cancelled confirmation.** As a booker, I undo a cancelled confirmation when I cancelled the wrong booking, so that it goes back to confirmed.
- Given a *cancelled* booking that was confirmed before it was cancelled, when I ask to undo the cancellation, then it is *confirmed*.
- Given a booking that is not *cancelled*, then it cannot be un-cancelled.
- *Back office:* I am asked "Undo cancellation? The booking will go back to confirmed." and it runs after yes.
- Checked through: CLI · back office.

## How the stories are tested

Same pattern as S1–S7: Dispatcher tests with `Surface::Mcp` and `Surface::Rest` and a `Principal` per role. One criterion = one test.

## Done when

- The five new actions pass `obop modules check --catalog --complete`.
- S8 through S12 each have passing module tests.
- Labels for the six bundled languages are added.
- The Bocket app can call the new actions through the REST API.
