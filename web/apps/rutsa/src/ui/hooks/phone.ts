import { useEffect, useState } from "react";
import { AppState, Keyboard } from "react-native";
import { locationReadiness, notificationsAllowed } from "../../native/permissions.ts";
import { onForeground } from "../system/foreground.ts";
import type { PhoneStatus } from "../view/status.ts";

/**
 * Whether the app is in front. In the background (the screen off during a drive, another app)
 * nothing is shown, so the clocks, the polls and the reads of the screens rest there, and read again
 * on the return; the location task records on, without them.
 */
export function useActive(): boolean {
  const [active, setActive] = useState(AppState.currentState !== "background");
  useEffect(() => {
    const subscription = AppState.addEventListener("change", (state) =>
      setActive(state !== "background"),
    );
    return () => subscription.remove();
  }, []);
  return active;
}

/**
 * A clock that ticks while mounted and the app is in front, every second by default; on the return
 * to the front it is set at once.
 */
export function useNow(intervalMs = 1000): number {
  const active = useActive();
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    if (!active) return;
    setNow(Date.now());
    const id = setInterval(() => setNow(Date.now()), intervalMs);
    return () => clearInterval(id);
  }, [intervalMs, active]);
  return now;
}

/**
 * What the phone says about recording (`ui/view/status.ts`): the readiness of the location and
 * whether notifications are allowed. Read now, on every return to the front (back from the
 * settings), and every 15 s while the app is in front, since location can be switched in the
 * quick settings without leaving the app. `null` until the first answer.
 */
export function usePhoneStatus(): PhoneStatus | null {
  const [status, setStatus] = useState<PhoneStatus | null>(null);
  useEffect(() => {
    let alive = true;
    const read = () => {
      Promise.all([locationReadiness(), notificationsAllowed()]).then(
        ([readiness, notifications]) =>
          alive &&
          setStatus((s) =>
            s?.readiness === readiness && s.notifications === notifications
              ? s
              : { readiness, notifications },
          ),
        () => undefined,
      );
    };
    const stop = onForeground(AppState, read);
    const timer = setInterval(() => {
      if (AppState.currentState !== "background") read();
    }, 15_000);
    return () => {
      alive = false;
      stop();
      clearInterval(timer);
    };
  }, []);
  return status;
}

/** Whether the keyboard is up. */
export function useKeyboardShown(): boolean {
  const [shown, setShown] = useState(false);
  useEffect(() => {
    const up = Keyboard.addListener("keyboardDidShow", () => setShown(true));
    const down = Keyboard.addListener("keyboardDidHide", () => setShown(false));
    return () => {
      up.remove();
      down.remove();
    };
  }, []);
  return shown;
}
