// The words of the AI assistant that are built, not written in a component: the four stops of the
// autonomy slider, the day headings of the history and what each step of a turn did. Each is a function, so the text is read in
// the language at the time of drawing (a switch of the language words it again).
import { fmt, inSentence, t } from "@obop/ui";
import { hasWord } from "../approvals/words.ts";
import { modelLabel } from "../format.ts";
import { actionTitle, modelPlural, modelTitle } from "../labels.ts";
import { findModel } from "../serverMessage.ts";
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

/** A command that a tool call ran: its model, its act and the input it was given. */
export type Ran = { model: string; act: string; input: unknown };

/** The command in a tool's name: `lead__create` is `create` of `lead`; null for a tool of its own. */
function parsed(name: string, input: unknown): Ran | null {
  const at = name.lastIndexOf("__");
  if (at <= 0 || name.startsWith("obop__")) return null;
  return { model: name.slice(0, at), act: name.slice(at + 2), input };
}

/**
 * The command behind a tool call: in two-step mode (an instance with many tools) `call_tool` is only
 * the door, and the command and its input are inside its own input. Null when the call ran none (it
 * looked for the right command).
 */
export function commandOf(c: { name?: string; input?: unknown }): Ran | null {
  if (c.name === "call_tool") {
    const inner = c.input as { name?: unknown; arguments?: unknown } | null | undefined;
    if (typeof inner?.name === "string") return parsed(inner.name, inner.arguments);
  }
  return parsed(c.name ?? "", c.input);
}

/** What a command does, in the names of the person's own menu: "Create lead", "Look up invoices". */
function commandWords({ model, act }: Pick<Ran, "model" | "act">): string {
  const info = findModel(model);
  const one = info ? modelTitle(info.model, info.module.id) : modelLabel(model, "");
  const name = inSentence(one);
  switch (act) {
    case "list":
    case "search":
    case "aggregate":
    case "count":
      return t("Look up {model}", {
        model: inSentence(info ? modelPlural(info.model, info.module.id) : one),
      });
    case "get":
      return t("Look up {model}", { model: name });
    case "create":
      return t("Create {model}", { model: name });
    case "update":
      return t("Change {model}", { model: name });
    case "delete":
      return t("Delete {model}", { model: name });
    case "bulk_create":
      return t("Create {model} records in bulk", { model: name });
    default: {
      const id = `${model}.${act}`;
      const action = actionTitle(info?.model.actions.find((x) => x.id === id) ?? { id });
      return hasWord(action, name) ? action : t("{action} {model}", { action, model: name });
    }
  }
}

/** The words of a tool's name alone (the server's lists in a note have nothing else). */
export function commandName(tool: string): string {
  const ran = parsed(tool.trim(), undefined);
  return ran ? commandWords(ran) : tool.replace(/_+/g, " ").trim();
}

/** The text of a step. */
export function stepName(c: { name?: string; input?: unknown }): string {
  const ran = commandOf(c);
  if (ran) return commandWords(ran);
  const own = c.name === "call_tool" ? "" : (c.name ?? "");
  if (own === "review_my_time") return t("Time checks");
  if (own === "search_tools" || own.startsWith("obop__")) return t("Look for the right command");
  return own.replace(/_+/g, " ").trim() || t("Step");
}
