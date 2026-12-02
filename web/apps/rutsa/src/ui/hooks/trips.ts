import { useEffect, useRef, useState } from "react";
import type { TripProgress } from "../../core/progress.ts";
import { startProgressReader } from "../../core/progress-reader.ts";
import type { TripRepository } from "../../core/repository.ts";
import type { Trip } from "../../core/types.ts";
import { onChange } from "../../native/bus.ts";
import { useActive } from "./phone.ts";

export interface Trips {
  /** Newest first. */
  trips: Trip[];
  /** The trip that records or is paused. */
  active: Trip | null;
  /** The trips have been read at least once. */
  loaded: boolean;
}

/**
 * The trips last read, by store: a screen that opens shows them at once and the fresh read
 * replaces them, so it never flashes empty (a trip's screen showed its bare frame while the list
 * was read again).
 */
const lastRead = new WeakMap<TripRepository, Trips>();

/**
 * The trips on this phone; read again whenever the bus says that a trip changed (`trips`), not for
 * the positions the location task stores (`fixes`), which change no list.
 */
export function useTrips(store: TripRepository): Trips {
  const [state, setState] = useState<Trips>(
    () => lastRead.get(store) ?? { trips: [], active: null, loaded: false },
  );
  useEffect(() => {
    let alive = true;
    const load = () => {
      Promise.all([store.listTrips(), store.activeTrip()]).then(
        ([trips, active]) => {
          const read = { trips, active, loaded: true };
          lastRead.set(store, read);
          if (alive) setState(read);
        },
        () => alive && setState((s) => ({ ...s, loaded: true })),
      );
    };
    load();
    const off = onChange((change) => {
      if (change === "trips") load();
    });
    return () => {
      alive = false;
      off();
    };
  }, [store]);
  return state;
}

/**
 * The count of the open trip (`TripRepository.progress`): read at once and when positions are
 * stored, at most every few seconds (`core/progress-reader.ts`), and at once again when the state
 * of the trip changes (Pause, Resume), whose time it changes. Not read while the app is in the
 * background (the reads of every position of a long trip would run all through a drive with the
 * screen off), and read at once on the return. `null` until it was read, and without a trip; the
 * count of the same trip stays on screen while it is read again.
 */
export function useProgress(
  store: TripRepository,
  tripId: string | null,
  state: string | null,
): TripProgress | null {
  const active = useActive();
  const [progress, setProgress] = useState<TripProgress | null>(null);
  const shownFor = useRef<string | null>(null);
  useEffect(() => {
    if (shownFor.current !== tripId) setProgress(null);
    shownFor.current = tripId;
    return startProgressReader<TripProgress | null>({
      id: active ? tripId : null,
      read: (id) => store.progress(id),
      subscribe: onChange,
      clock: () => Date.now(),
      set: setProgress,
      setTimeout: (run, ms) => setTimeout(run, ms),
      clearTimeout: (timer) => clearTimeout(timer as ReturnType<typeof setTimeout>),
    });
  }, [store, tripId, state, active]);
  return progress;
}
