// The searches an app offers without being asked: the open records of a model, the overdue ones,
// the person's own and this month's. The sidebar of a single-model app lists them, and an app's
// overview counts them. Each is a list search (query.ts Cond facets) and the same conditions as
// `<model>.search` filters, so the count on a card is what the list behind it shows.
import { msgx } from "@obop/ui";
import type { FieldMeta, ModelMeta, ServerFilter } from "./api.ts";
import { encodeState, type Cond } from "./query.ts";
import { stateFieldOf, isIdLike } from "./presentation.ts";
import { governedNames } from "./workflow.ts";
import { DUE, EXPIRY, waitingStates } from "./filters.ts";
import { dueStates } from "./views/listLayout.ts";

/** The governed status field of a model (a select an action moves), or undefined. */
export function statusOf(model: ModelMeta): FieldMeta | undefined {
  const s = stateFieldOf(model);
  return s && (s.governed === true || governedNames(model).has(s.name)) ? s : undefined;
}

/** The states in which a record still waits (`waitingStates`); none without a status. */
export function openStates(model: ModelMeta): string[] {
  const s = statusOf(model);
  return s ? waitingStates(model, s) : [];
}

/**
 * A date by which a record should be done (due_on, deadline, expected_on, ...), else one at which
 * it expires. The last day of a period (`end_on`) is neither: a holiday that is over is not late.
 */
export function dueFieldOf(model: ModelMeta): FieldMeta | undefined {
  const dates = model.fields.filter((f) => f.kind === "date");
  return dates.find((f) => DUE.test(f.name)) ?? dates.find((f) => EXPIRY.test(f.name));
}

/**
 * The text field that names the person a record belongs to: the field the row rules of D58 use
 * (`access.own`), else a field named for a person (assignee, responsible, employee, ...). Holds a
 * user name, so it can be compared with the person signed in.
 */
const PERSON =
  /^(assignee|assigned_to|responsible|owner|employee|driver|worker|requested_by|user|salesperson|technician)$/;
export function personFieldOf(model: ModelMeta): FieldMeta | undefined {
  const own = model.access?.own;
  const byRule = own ? model.fields.find((f) => f.name === own && f.kind === "text") : undefined;
  return byRule ?? model.fields.find((f) => f.kind === "text" && PERSON.test(f.name));
}

/** The date a record is filed under: the first required date, else the first date. */
export function mainDateOf(model: ModelMeta): FieldMeta | undefined {
  const dates = model.fields.filter((f) => f.kind === "date" && !isIdLike(f));
  return dates.find((f) => f.required) ?? dates[0];
}

/** Today in the browser's zone, `YYYY-MM-DD`. */
export function today(now = new Date()): string {
  const p = (n: number) => String(n).padStart(2, "0");
  return `${now.getFullYear()}-${p(now.getMonth() + 1)}-${p(now.getDate())}`;
}

/** The day before `day`. */
export function dayBefore(day: string): string {
  const d = new Date(`${day}T00:00:00Z`);
  d.setUTCDate(d.getUTCDate() - 1);
  return d.toISOString().slice(0, 10);
}

export type QuickFilter = {
  key: "open" | "overdue" | "mine" | "month";
  label: string;
  /** The list search (`st` of the route is `encodeState({ facets, group: [] })`). */
  facets: Cond[];
  /** The same as `<model>.search` filters, for a count. */
  filter: ServerFilter[];
  /** This month: the date it is on, which its words name. */
  field?: FieldMeta;
};

/** Message ids in the context `filter`: show them with `tx("filter", label)`. */
const LABELS = {
  open: msgx("filter", "Open"),
  overdue: msgx("filter", "Overdue"),
  expired: msgx("filter", "Expired"),
  mine: msgx("filter", "Mine"),
  month: msgx("filter", "This month"),
};

/**
 * The quick searches of a model, the ones that apply to it: Open (a status with open states that
 * is not all of them), Overdue (a due date before today on an open record), Mine (a person field
 * equal to `user`) and This month (the main date in the current month). Labels are message ids of
 * the context `filter`: show them with `tx("filter", label)`.
 */
export function quickFilters(model: ModelMeta, user: string, day = today()): QuickFilter[] {
  const out: QuickFilter[] = [];
  const s = statusOf(model);
  const open = openStates(model);
  const openFacet: Cond[] = s && open.length ? [{ op: "is", f: s.name, v: open }] : [];
  const openFilter: ServerFilter[] =
    s && open.length
      ? [
          open.length === 1
            ? { field: s.name, op: "eq", value: open[0] }
            : { field: s.name, op: "in", value: open },
        ]
      : [];
  if (s && open.length && open.length < (s.options?.length ?? 0))
    out.push({ key: "open", label: LABELS.open, facets: openFacet, filter: openFilter });
  const due = dueFieldOf(model);
  // The states in which the date still counts, the same for everyone. Where a draft is the only
  // one, a date that has passed says nothing is overdue (posting an invoice does not pay it).
  const still = s && due ? (dueStates(model, due) ?? []) : [];
  if (s && due && still.length && !(still.length === 1 && still[0] === "draft")) {
    const max = dayBefore(day);
    const all = still.length === (s.options?.length ?? 0);
    const facets: Cond[] = all ? [] : [{ op: "is", f: s.name, v: still }];
    const filter: ServerFilter[] = all
      ? []
      : [
          still.length === 1
            ? { field: s.name, op: "eq", value: still[0] }
            : { field: s.name, op: "in", value: still },
        ];
    out.push({
      key: "overdue",
      label: EXPIRY.test(due.name) ? LABELS.expired : LABELS.overdue,
      facets: [...facets, { op: "range", f: due.name, max }],
      filter: [...filter, { field: due.name, op: "lte", value: max }],
    });
  }
  const person = personFieldOf(model);
  if (person && user)
    out.push({
      key: "mine",
      label: LABELS.mine,
      facets: [{ op: "is", f: person.name, v: [user] }],
      filter: [{ field: person.name, op: "eq", value: user }],
    });
  const date = mainDateOf(model);
  if (date) {
    const month = day.slice(0, 7);
    const [y, m] = month.split("-").map(Number) as [number, number];
    const next = m === 12 ? `${y + 1}-01-01` : `${y}-${String(m + 1).padStart(2, "0")}-01`;
    out.push({
      key: "month",
      label: LABELS.month,
      field: date,
      facets: [{ op: "month", f: date.name, v: month }],
      filter: [
        { field: date.name, op: "gte", value: `${month}-01` },
        { field: date.name, op: "lt", value: next },
      ],
    });
  }
  return out;
}

/** The `st` of a route that shows a quick filter. */
export const quickState = (q: Pick<QuickFilter, "facets">): string =>
  encodeState({ facets: q.facets, group: [] });
