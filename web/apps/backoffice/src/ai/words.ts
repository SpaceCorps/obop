// The words of the AI assistant that are built, not written in a component: the four stops of the
// autonomy slider and the day headings of the history. Each is a function, so the text is read in
// the language at the time of drawing (a switch of the language words it again).
import { fmt, t } from "@obop/ui";
import type { Autonomy } from "./aiApi.ts";

export type Stop = { level: Autonomy; label: string; sentence: string };

export function stops(): Stop[] {
  return [
    {
      level: 0,
      label: t("Read only"),
      sentence: t("Reads and answers. Changes nothing."),
    },
    {
      level: 1,
      label: t("Read and draft"),
      sentence: t(
        "Also creates and edits records, and they apply at once. It cannot post, send, pay or delete.",
      ),
    },
    {
      level: 2,
      label: t("Assistant"),
      sentence: t("Proposes changes. Each one waits in your approvals inbox until you approve it."),
    },
    {
      level: 3,
      label: t("Full"),
      sentence: t(
        "Creates and edits records at once. Posting, sending, paying, deleting and moving a status still wait for you. It can never approve anything or touch users and keys.",
      ),
    },
  ];
}

const DAY = 86_400_000;
const startOfDay = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();

/** The heading a session sits under: Today, Yesterday, the weekday for a week, then the date. */
export function dayHeading(iso: string, now = new Date()): string {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return t("Earlier");
  const days = Math.round((startOfDay(now) - startOfDay(d)) / DAY);
  if (days <= 0) return t("Today");
  if (days === 1) return t("Yesterday");
  if (days < 7) return fmt.dateOf(d, { weekday: "long" });
  return fmt.dateOf(d, {
    day: "numeric",
    month: "long",
    ...(d.getFullYear() === now.getFullYear() ? {} : { year: "numeric" }),
  });
}

/** Sessions in the order given (newest first), cut into groups by day heading. */
export function groupByDay<T extends { updated_at: string }>(
  rows: T[],
  now = new Date(),
): { heading: string; rows: T[] }[] {
  const out: { heading: string; rows: T[] }[] = [];
  for (const r of rows) {
    const heading = dayHeading(r.updated_at, now);
    const last = out[out.length - 1];
    if (last && last.heading === heading) last.rows.push(r);
    else out.push({ heading, rows: [r] });
  }
  return out;
}

/**
 * What the empty chat says about the level the assistant works at: what it can do and what waits for
 * the person. It states what the level does (docs/DEPLOY.md, "The agent"); at the levels that apply
 * edits at once it says so, and it does not promise a review that does not happen there.
 */
export function welcome(level: Autonomy): string {
  switch (level) {
    case 0:
      return t(
        "Ask me to find records and answer questions about them. I can only read: I cannot change anything.",
      );
    case 1:
      return t(
        "Ask me to find records, or to create and edit them. I use the same commands you do. What I create or edit is saved at once, and I cannot post, send, pay or delete anything.",
      );
    case 3:
      return t(
        "Ask me to find, create or edit records. I use the same commands you do. What I create or edit is saved at once. Posting, sending, paying, deleting and moving a status wait in your approvals inbox for you.",
      );
    default:
      return t(
        "Ask me to find records, or to create or change them. I use the same commands you do, so every change I make waits in your approvals inbox until you approve it.",
      );
  }
}

/** The command behind a tool call: the name of a wrapper (two-step mode) is not what was done. */
function commandOf(c: { name?: string; input?: unknown }): string | undefined {
  if (c.name === "call_tool") {
    const inner = (c.input as { name?: unknown } | null | undefined)?.name;
    if (typeof inner === "string" && inner) return inner;
  }
  return c.name;
}

/** The text of a tool call's name: `lead__create` as "lead create", also behind `call_tool`. */
export const stepName = (c: { name?: string; input?: unknown }): string =>
  (commandOf(c) ?? "").replace(/__/g, " ").replace(/_/g, " ").trim() || t("Step");
