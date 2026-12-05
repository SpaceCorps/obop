/**
 * What changed in the store: `trips` when an action changed a trip (Start, Pause, Stop, its
 * details, a trip added or deleted), `fixes` when the location task stored positions of the open
 * trip. A list of trips does not change with a position, so it reads again on `trips` only; the
 * count of the open trip reads on both.
 */
export type Change = "trips" | "fixes";

/**
 * A signal that the trips have changed. The screens that are open read again when it fires. It
 * carries what changed and no data, so nothing about a route passes through it.
 *
 * After `mileage-app` (`src/native/bus.ts`), with the kind of the change.
 */
const listeners = new Set<(change: Change) => void>();

export function emitChange(change: Change = "trips"): void {
  for (const listener of listeners) listener(change);
}

/** Calls `listener` on every change, with its kind; the answer removes it again. */
export function onChange(listener: (change: Change) => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}
