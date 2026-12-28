// Which toasts stay on the screen when a new one comes (U158, U202).
import type { ToastItem } from "@obop/ui";

/**
 * A toast, what it is about (the form it speaks of, when it speaks of one) and whether a later
 * success takes it back (`untilOk`: a note about a form check, U202).
 */
export type AppToast = ToastItem & { about?: string; untilOk?: boolean };

/**
 * The toasts on screen once `next` comes. It replaces the same message said before in the same
 * tone, and the refusals and notes about the same thing (`about`). One success at a time, the
 * newest: a run of saves does not stack a column of toasts, and a success also takes back the
 * notes marked `untilOk`. Errors and notes stay, at most three, until they time out or are
 * dismissed.
 */
export function withToast(list: AppToast[], next: AppToast): AppToast[] {
  const replaced = (x: AppToast) =>
    (next.tone === "ok" && (x.tone === "ok" || !!x.untilOk)) ||
    (x.text === next.text && x.tone === next.tone) ||
    (next.about !== undefined && x.about === next.about && x.tone !== "ok");
  return [...list.filter((x) => !replaced(x)).slice(-2), next];
}
