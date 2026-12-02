import { useEffect, useState } from "react";
import { databaseProblem, type DatabaseProblem } from "../../core/open-db.ts";
import type { TripRepository } from "../../core/repository.ts";
import { databaseInfo, getStore } from "../../native/store.ts";

/**
 * The hooks of `ui/hooks/` hold what the screens read in the state of a screen and read it again
 * when the bus says that the trips changed; what they wrap is tested where it lives (`core/` and
 * `native/`).
 *
 * After `mileage-app` (`src/ui/hooks.ts`), without the session, the sync and the sign-in.
 */

export type Loaded =
  | { state: "loading" }
  | { state: "ready"; store: TripRepository; recoveredStaleFile: boolean }
  | { state: "failed"; message: string; problem: DatabaseProblem };

/**
 * Opens the encrypted database. `retry` tries again after a failure (a failed open is not
 * remembered by `getStore`), also after the trips were erased.
 */
export function useStore(): Loaded & { retry: () => void } {
  const [loaded, setLoaded] = useState<Loaded>({ state: "loading" });
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    let alive = true;
    setLoaded({ state: "loading" });
    Promise.all([getStore(), databaseInfo()]).then(
      ([store, info]) =>
        alive && setLoaded({ state: "ready", store, recoveredStaleFile: info.recoveredStaleFile }),
      (error: unknown) =>
        alive &&
        setLoaded({
          state: "failed",
          message: error instanceof Error ? error.message : String(error),
          problem: databaseProblem(error),
        }),
    );
    return () => {
      alive = false;
    };
  }, [attempt]);
  return { ...loaded, retry: () => setAttempt((n) => n + 1) };
}
