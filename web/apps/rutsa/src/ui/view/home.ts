import type { Trip } from "../../core/types.ts";

/**
 * What the home screen and the record widget show besides the totals (`totals` of
 * `core/present.ts`): the last trip and how long it took. Pure, so it is tested.
 */

/** The newest trip that has ended, recorded or added by hand; `null` before the first. */
export function lastEndedTrip(trips: readonly Trip[]): Trip | null {
  let last: Trip | null = null;
  for (const trip of trips) {
    if (trip.state === "ended" && (last === null || trip.startedAt > last.startedAt)) last = trip;
  }
  return last;
}

/**
 * How long an ended trip took: a recorded one without its pauses (`closedMs`, the sum of its
 * segments, from the store), one added by hand from its start to its end. `null` while the
 * segments of a recorded trip are not read yet. The home screen showed it with the last trip until
 * D5, which keeps only the km and when; the screen of a trip (D6) shows it.
 */
export function tripDurationMs(
  trip: Pick<Trip, "source" | "startedAt" | "endedAt">,
  closedMs: number | null,
): number | null {
  if (trip.source === "manual")
    return Math.max(0, (trip.endedAt ?? trip.startedAt) - trip.startedAt);
  return closedMs;
}
