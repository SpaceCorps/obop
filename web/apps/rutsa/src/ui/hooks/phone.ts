import { useEffect, useState } from "react";
import { AppState, Keyboard } from "react-native";
import { locationReadiness, notificationsAllowed } from "../../native/permissions.ts";
import { onForeground } from "../system/foreground.ts";
import type { PhoneStatus } from "../view/status.ts";

/** A clock that ticks while mounted, every second by default. */
export function useNow(intervalMs = 1000): number {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const id = setInterval(() => setNow(Date.now()), intervalMs);
    return () => clearInterval(id);
  }, [intervalMs]);
  return now;
}

/**
 * What the phone says about recording (`ui/view/status.ts`): the readiness of the location and
 * whether notifications are allowed. Read now, on every return to the front (back from the
 * settings), and every 15 s, since location can be switched in the quick settings without leaving
 * the app. `null` until the first answer.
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
    const timer = setInterval(read, 15_000);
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
