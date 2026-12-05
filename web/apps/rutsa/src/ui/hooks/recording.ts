import { useEffect, useState } from "react";
import { AppState } from "react-native";
import type { Ensured } from "../../core/recording.ts";
import { ensureRecording } from "../../native/actions.ts";
import { isRecording } from "../../native/recorder.ts";
import { onForeground } from "../system/foreground.ts";
import { useActive } from "./phone.ts";
import { settleRegistered } from "../view/recording-view.ts";

/**
 * Whether the location updates are registered with the system, asked every 5 s while `asking`
 * (a trip records) and the app is in front: `false` then means that the trip records nothing, said
 * only after the answers were `false` for `STUCK_AFTER_MS` (`settleRegistered`), so a moment
 * without updates (Stop, before the trips are read again) shows nothing. `null` before that, and
 * while not asking.
 */
export function useRegistered(asking: boolean): boolean | null {
  const active = useActive();
  const [registered, setRegistered] = useState<boolean | null>(null);
  useEffect(() => {
    setRegistered(null);
    if (!asking || !active) return;
    let alive = true;
    let falseSince: number | null = null;
    const ask = () => {
      isRecording().then(
        (r) => {
          if (!alive) return;
          const settled = settleRegistered(r, falseSince, Date.now());
          falseSince = settled.falseSince;
          setRegistered(settled.shown);
        },
        () => undefined,
      );
    };
    ask();
    const timer = setInterval(ask, 5000);
    return () => {
      alive = false;
      clearInterval(timer);
    };
  }, [asking, active]);
  return registered;
}

/** What the last check of the recording found (`Recording.ensure`), and when. */
export type Check =
  | { kind: "done"; ensured: Ensured; at: number }
  | { kind: "failed"; error: unknown; at: number };

/**
 * The check of a recording (C5): when the app opens and whenever it comes back to the front, a
 * trip that records gets its location updates started again if Android ended the app's process,
 * and updates left running without a recording trip are stopped. It runs at the level of the app,
 * whatever screen is open. `null` until the first check has answered.
 */
export function useRecordingCheck(): Check | null {
  const [check, setCheck] = useState<Check | null>(null);
  useEffect(() => {
    let alive = true;
    const stop = onForeground(AppState, () => {
      ensureRecording().then(
        (ensured) => alive && setCheck({ kind: "done", ensured, at: Date.now() }),
        (error: unknown) => alive && setCheck({ kind: "failed", error, at: Date.now() }),
      );
    });
    return () => {
      alive = false;
      stop();
    };
  }, []);
  return check;
}
