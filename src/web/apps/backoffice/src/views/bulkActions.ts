// The actions of the ticked rows of a list (U109, U239): what each record can run now is what its
// own panel offers (`nextActions`), without what the server would refuse for it and without what
// an app's screen does one record at a time (`oneAtATime`).
import type { Command, ModelMeta, Row } from "../api.ts";
import { recordExtensionOf } from "../extensions.ts";
import { nextActions } from "../presentation.ts";
import { notForRecord } from "../workflow.ts";

export function runnableOn(model: ModelMeta, row: Row): Command[] {
  const n = nextActions(model, row);
  const single = recordExtensionOf(model.name).oneAtATime;
  return [...(n.primary ? [n.primary] : []), ...n.secondary, ...n.danger].filter(
    (a) => !notForRecord(model, a, row) && !single.includes(a.id),
  );
}

export type BulkAction = {
  action: Command;
  /** The records among those given that it fits. */
  rows: Row[];
  /** It refuses, cancels or removes. */
  danger: boolean;
};

/**
 * Each action some of these records can run, in the model's order. `primary`: the next step of the
 * most records, if any has one.
 */
export function bulkActions(
  model: ModelMeta,
  rows: readonly Row[],
): { actions: BulkAction[]; primary?: BulkAction } {
  const by = new Map<string, BulkAction>();
  const next = new Map<string, number>();
  for (const row of rows) {
    const n = nextActions(model, row);
    if (n.primary) next.set(n.primary.id, (next.get(n.primary.id) ?? 0) + 1);
    for (const a of runnableOn(model, row)) {
      const danger = n.danger.includes(a);
      const at = by.get(a.id) ?? { action: a, rows: [], danger };
      at.rows.push(row);
      by.set(a.id, at);
    }
  }
  const actions = model.actions.flatMap((a) => by.get(a.id) ?? []);
  const primary = actions
    .filter((a) => next.has(a.action.id))
    .sort((a, b) => next.get(b.action.id)! - next.get(a.action.id)!)[0];
  return { actions, ...(primary && { primary }) };
}
