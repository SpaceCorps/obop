// The records behind an answer: what the tools of a turn read or changed, as links into the back
// office. A call names its command (`lead__create`) and the `tool` row of the chat holds what it
// answered, so the panel knows the model, the id and, for a row that came back, the record's title.
// A model the person does not see in the menu has no page here, so it gets no link (`linkTo`).
import { titleOf } from "../presentation.ts";
import { findModel } from "../serverMessage.ts";
import { modelPlural, modelTitle } from "../labels.ts";
import type { Row } from "../api.ts";
import type { ToolCall } from "./aiApi.ts";
import { commandOf } from "./words.ts";

export type Touched = { href: string; title: string; changed: boolean };

/** The most links under one answer: more would be a list of their own. */
const MOST = 6;
const LISTS = new Set(["list", "search", "aggregate", "count"]);
const isObject = (v: unknown): v is Record<string, unknown> =>
  typeof v === "object" && v !== null && !Array.isArray(v);

/** The record a tool answered with, when it answered with one. A result the chat cut is not read. */
function rowOf(output: string | undefined): Row | null {
  if (!output) return null;
  try {
    const v = (JSON.parse(output) as { value?: unknown }).value;
    return isObject(v) && typeof v.id === "string" ? (v as Row) : null;
  } catch {
    return null;
  }
}

/**
 * The links of a turn: the records it changed first, then the ones it opened, then the lists it
 * looked through, each once. A change that waits for approval has its own card, and a call that
 * failed or was refused touched nothing.
 */
export function touchedBy(
  calls: readonly ToolCall[],
  outputs: Readonly<Record<string, string>>,
  linkTo: (model: string, opts?: { id?: string }) => string | null,
): Touched[] {
  const found = new Map<string, Touched & { rank: number }>();
  for (const c of calls) {
    if (c.status !== undefined && c.status !== "ok") continue;
    const command = commandOf(c);
    const info = command && findModel(command.model);
    if (!command || !info || command.act === "delete") continue;
    const app = info.module.id;
    const list = LISTS.has(command.act) || command.act.startsWith("bulk_");
    const row = c.id ? rowOf(outputs[c.id]) : null;
    const input = command.input as { id?: unknown } | undefined;
    const id = row?.id ?? (typeof input?.id === "string" ? input.id : "");
    if (!list && !id) continue;
    const link = linkTo(command.model, list ? {} : { id });
    if (!link) continue;
    const changed = !list && command.act !== "get";
    const title = list
      ? modelPlural(info.model, app)
      : row
        ? titleOf(info.model, row, { moduleId: app })
        : modelTitle(info.model, app);
    const rank = changed ? 0 : list ? 2 : 1;
    const before = found.get(link);
    if (!before || rank < before.rank) found.set(link, { href: link, title, changed, rank });
  }
  return [...found.values()].sort((a, b) => a.rank - b.rank).slice(0, MOST);
}
