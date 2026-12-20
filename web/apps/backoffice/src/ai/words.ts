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
      sentence: t("Also drafts records. Nothing is posted, sent or paid."),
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
        "Applies drafts at once. Posting, sending and paying still wait for you. It can never approve anything or touch users and keys.",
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

/** The text of a tool call's name: `lead__create` as "lead create". */
export const stepName = (name: string | undefined): string =>
  (name ?? "").replace(/__/g, " ").replace(/_/g, " ").trim() || t("Step");
