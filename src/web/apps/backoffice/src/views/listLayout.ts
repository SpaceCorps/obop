// What the list view shows, decided without React (lane L2 of the UI plan): the columns that fit,
// the roles of a phone card, which cells edit in place, which dates are due, and the order a list
// starts in. Everything reads the presentation engine (presentation.ts), so a D95 hint the server
// sends (`ui.list`, `ui.order`, `ui.aggregate`, `ui.warn_before_days`, `readonly`) wins over the
// heuristics here without a change to this file.
import type { FieldMeta, ModelMeta, Row, ServerOrder } from "../api.ts";
import { isEmpty, optionLabel } from "../format.ts";
import {
  defaultOrder,
  isDueLike,
  keptDate,
  keptMoney,
  listColumns,
  stateFieldOf,
  summable,
  templateFields,
  titleFieldsOf,
  toneOf,
} from "../presentation.ts";
import type { Sort } from "../query.ts";

/** Room the list keeps for the selection column, in pixels. */
const SELECT_COL = 52;

/**
 * The columns of the list at `width` pixels: the person's own choice when they made one (names
 * that no longer exist are dropped), else the presentation engine's ranking for that width.
 */
export function chooseColumns(
  model: ModelMeta,
  fields: FieldMeta[],
  width: number,
  rows: readonly Row[],
  custom: readonly string[] | null,
): FieldMeta[] {
  if (custom && custom.length) {
    const own = custom
      .map((n) => fields.find((f) => f.name === n))
      .filter((f): f is FieldMeta => !!f);
    if (own.length) return own;
  }
  // listColumns keeps 48 px for the selection column itself.
  return listColumns(model, Math.max(0, width - (SELECT_COL - 48)), { fields, rows });
}

/**
 * How the first column draws a record. `title`: the record's whole title (titleOf), because the
 * column is the first field of the title and the rest of the title is not a column of its own.
 * `value`: the field's own value as plain text (a ref is never a link there).
 */
export function firstColumnMode(model: ModelMeta, cols: readonly FieldMeta[]): "title" | "value" {
  const first = cols[0];
  if (!first) return "value";
  const names = titleFieldsOf(model);
  if (names[0] !== first.name) return "value";
  const rest = names.slice(1);
  return rest.length > 0 && rest.every((n) => cols.some((c) => c.name === n)) ? "value" : "title";
}

/** The fields a phone card shows, by role. Every key but `title` may be missing. */
export type CardRoles = {
  /** The first column: the card's title. */
  title?: FieldMeta;
  state?: FieldMeta;
  /** The amount on the right of the second line. */
  money?: FieldMeta;
  /**
   * The candidates for the muted second line, best first: the number, the fields of the
   * package's line under a title, the refs, the dates (a deadline first), then the other fields.
   * `cardMeta` picks what a record has filled in.
   */
  number?: FieldMeta;
  subtitle: FieldMeta[];
  refs: FieldMeta[];
  dates: FieldMeta[];
  others: FieldMeta[];
  /** An image drawn as the card's avatar. */
  image?: FieldMeta;
  /** More than one amount is shown (debit and credit): each is named. */
  namedMoney?: boolean;
};

export { isDueLike };

/**
 * The card of a record on a phone: the title in bold with the status on the right, then the
 * number, main ref and date muted with the amount on the right. Chosen from the same ranking the
 * columns use (`ui.list` included), never by position.
 */
export function cardRoles(model: ModelMeta, fields: FieldMeta[], rows: readonly Row[]): CardRoles {
  const ranked = listColumns(model, 100_000, { fields, rows });
  const stateName = stateFieldOf(model)?.name;
  const titleNames = new Set(titleFieldsOf(model));
  // Without a state, a select with colours (a consent) is the badge.
  const state =
    fields.find((f) => f.name === stateName) ??
    fields.find((f) => f.kind === "select" && f.ui?.tones && !titleNames.has(f.name));
  const title = ranked.find((f) => f !== state);
  // The title is made of the title fields, so another first column is still to be said.
  if (title && !titleNames.size) titleNames.add(title.name);
  const rest = ranked.filter((f) => f !== state && !titleNames.has(f.name));
  const moneys = rest.filter((f) => f.kind === "money");
  // Without an amount, the number the record is about (hours, km, days) takes the amount's place.
  const money =
    moneys.find((f) => summable(f, model)) ?? moneys[0] ?? measureColumn(model, rest)[0];
  const number = fields.find((f) => f.sequence && !titleNames.has(f.name));
  const isDate = (f: FieldMeta) => f.kind === "date" || f.kind === "datetime";
  const dates = [...rest.filter(isDueLike), ...rest.filter((f) => isDate(f) && !isDueLike(f))];
  const refs = rest.filter((f) => f.kind === "ref");
  const others = rest.filter(
    (f) => f !== money && f !== number && f.kind !== "ref" && !isDate(f) && f.kind !== "bool",
  );
  const image = fields.find((f) => f.kind === "image" && f.class !== "special_category");
  const subtitle = [...new Set(templateFields(model.ui?.subtitle ?? ""))]
    .filter((n) => !titleNames.has(n) && n !== state?.name && n !== money?.name)
    .flatMap((n) => fields.find((f) => f.name === n) ?? []);
  return {
    ...(title ? { title } : {}),
    ...(state ? { state } : {}),
    ...(money ? { money } : {}),
    ...(number ? { number } : {}),
    subtitle,
    refs,
    dates,
    others,
    ...(image ? { image } : {}),
    ...(moneys.length > 1 ? { namedMoney: true } : {}),
  };
}

/**
 * The muted second line of one record's card: its number, the fields of the package's line under a
 * title, its first other ref that is filled in, its first date that is filled in (a deadline
 * first); a record with fewer than two of those (a contact) shows its next filled fields instead.
 */
export function cardMeta(roles: CardRoles, row: Row): FieldMeta[] {
  const set = (f: FieldMeta | undefined): f is FieldMeta => !!f && !isEmpty(row[f.name]);
  const out = [...new Set([roles.number, ...roles.subtitle].filter(set))];
  const unsaid = (f: FieldMeta) => set(f) && !out.includes(f);
  for (const next of [roles.refs.find(unsaid), roles.dates.find(set)])
    if (next && !out.includes(next)) out.push(next);
  for (const f of roles.others) {
    if (out.length >= 2) break;
    if (unsaid(f)) out.push(f);
  }
  return out;
}

/**
 * Whether the list adds a column up: presentation.ts `summable`, except that a count of days on
 * master data (payment terms, lead times of a vendor) is a setting, not an amount of something.
 */
export function listSummable(f: FieldMeta, model: ModelMeta): boolean {
  if (!f.ui?.aggregate && f.kind === "number" && f.name.endsWith("_days") && isMasterData(model))
    return false;
  return summable(f, model);
}

/** A model without a workflow and without a required date: contacts, products, vendors, accounts. */
export function isMasterData(model: ModelMeta): boolean {
  const state = stateFieldOf(model);
  const workflow =
    !!state && (state.governed === true || model.actions.some((a) => a.field === state.name));
  const dated = model.fields.some(
    (f) => (f.kind === "date" || f.kind === "datetime") && f.required,
  );
  return !workflow && !dated;
}

/** A number or a code: short, and no name of a row by itself. */
const isNumberColumn = (f: FieldMeta) => !!f.sequence || f.name === "code";

/**
 * The column that says what a row is about, when the first column does not. Behind a number or a
 * code: the first ref or text of the title among the columns, else the first ref (a move's
 * product, a purchase order's vendor). Behind a first column that is no part of the title (the
 * event of an attendee, the date of a shift): the first ref or text of the title (U175).
 */
export function nameColumn(model: ModelMeta, cols: readonly FieldMeta[]): FieldMeta | undefined {
  const first = cols[0];
  if (!first) return undefined;
  const titled = titleFieldsOf(model).map((n) => cols.find((f) => f.name === n));
  const named = titled.find((f): f is FieldMeta => !!f && f !== first && wordy(f));
  if (isNumberColumn(first)) return named ?? cols.find((f) => f !== first && f.kind === "ref");
  // Without a title template the title is only a guess: a first column of text stays the name.
  const text = first.kind === "text" || first.kind === "longtext";
  if (titled.includes(first) || (text && !model.ui?.title)) return undefined;
  return named;
}

/**
 * The columns without the `n` lowest-ranked ones that may go: the kept ones (`keptColumns`;
 * without them the first amount), the `name` column, the warning date (`keptDate`), the status
 * (last) and the first column stay, and the other amounts go after the rest. Where another column
 * names the row, the first one stays only as a number or a code. ListView drops one more while
 * the table is wider than its box, since the widths presentation.ts estimates cannot know the
 * words in the cells.
 */
export function trimColumns(
  cols: readonly FieldMeta[],
  n: number,
  state?: string,
  kept?: readonly FieldMeta[],
  name?: FieldMeta,
): FieldMeta[] {
  const keep = new Set<FieldMeta>(kept ?? cols.filter((f) => f.kind === "money").slice(0, 1));
  const first = cols[0];
  if (first && (!name || isNumberColumn(first))) keep.add(first);
  if (name) keep.add(name);
  const date = keptDate(cols);
  if (date) keep.add(date);
  const last = cols.at(-1);
  if (last && last.name === state) keep.add(last);
  const out = [...cols];
  let left = n;
  for (const amounts of [false, true])
    for (let i = out.length - 1; i >= 0 && left > 0; i--)
      if (!keep.has(out[i]!) && (out[i]!.kind === "money") === amounts) {
        out.splice(i, 1);
        left--;
      }
  return out;
}

/** How many columns `trimColumns` may still take away. */
export const droppable = (
  cols: readonly FieldMeta[],
  state?: string,
  kept?: readonly FieldMeta[],
  name?: FieldMeta,
) => cols.length - trimColumns(cols, cols.length, state, kept, name).length;

/**
 * The columns that stay like the title when the width shrinks: the amounts (`keptMoney`), else the
 * number of `ui.card_sum`, else the first summed number (`ui.aggregate = "sum"`, a duration, km, a
 * quantity), else the number the report measures: what a list is about when it has no amount.
 */
export function measureColumn(model: ModelMeta, cols: readonly FieldMeta[]): FieldMeta[] {
  const money = keptMoney(model, cols);
  if (money.length) return money;
  const sum = model.ui?.card_sum;
  const report = model.ui?.report?.measure;
  const numbers = cols.filter((f) => f.kind === "number" || f.kind === "decimal");
  const measure =
    numbers.find((f) => f.name === sum) ??
    numbers.find((f) => listSummable(f, model)) ??
    numbers.find((f) => f.name === report);
  return measure ? [measure] : [];
}

/**
 * The columns that stay like the title when the width shrinks: `measureColumn`; where a list has
 * no number it is about, the refs and texts of the title (the person of a shift, the sender of a
 * form).
 */
export function keptColumns(model: ModelMeta, cols: readonly FieldMeta[]): FieldMeta[] {
  const measure = measureColumn(model, cols);
  if (measure.length) return measure;
  const titled = titleFieldsOf(model);
  return cols.filter((f) => titled.includes(f.name) && wordy(f));
}

/** A column whose values are words of any length (a name, a subject, a ref): it takes the slack. */
const wordy = (f: FieldMeta) =>
  !isNumberColumn(f) && (f.kind === "text" || f.kind === "longtext" || f.kind === "ref");

/** The base width of a column by kind, in pixels: wide enough for its usual values. */
const KIND_WIDTH: Partial<Record<FieldMeta["kind"], number>> = {
  ref: 180,
  date: 136,
  datetime: 196,
  money: 136,
  decimal: 128,
  number: 104,
  bool: 88,
  select: 140,
  text: 176,
  longtext: 220,
  image: 72,
  file: 168,
};
/** The first column's base width for a name; it also takes the larger share of what is left. */
export const TITLE_WIDTH = 280;
/** Room the selection column takes (list.css .list .selcol). */
const SELECT_WIDTH = 52;

/**
 * A column's width in pixels: its kind's, widened for a long head (about 7.2 px a character plus
 * the padding and the sort mark), at most 260. The table is laid out fixed with these widths, and
 * the browser shares any room left over among the columns in proportion.
 */
export function columnWidth(f: FieldMeta, head: string, first = false): number {
  // A number or a code is short ("SO-00027"); a name or a description is long.
  const short = isNumberColumn(f);
  // A first column that is a date or a number is as wide as its kind, not as a name.
  if (first && !short && f.kind !== "ref" && f.kind !== "text" && f.kind !== "longtext")
    return Math.round(Math.max(KIND_WIDTH[f.kind] ?? 160, head.length * 7.2 + 44));
  if (first) return short ? 160 : f.kind === "ref" ? 200 : TITLE_WIDTH;
  const base = short ? 150 : f.kind === "select" ? badgeWidth(f) : (KIND_WIDTH[f.kind] ?? 160);
  return Math.round(Math.min(260, Math.max(base, head.length * 7.2 + 44)));
}

/**
 * A status column is as wide as its longest option drawn as a badge (dot and padding), between 96
 * and 220 px: a list of short states ("Requested") leaves the rest to the title (R7), and a long
 * one ("Non-current liabilities") is not cut (U073).
 */
function badgeWidth(f: FieldMeta): number {
  const longest = Math.max(0, ...(f.options ?? []).map((o) => optionLabel(o, f).length));
  return longest ? Math.min(220, Math.max(96, Math.round(longest * 6.2 + 68))) : 140;
}

/** The narrowest a first column is squeezed to so that the status and the amount stay in view. */
const TITLE_FLOOR = 160;

/**
 * The columns that fit `width` pixels and their widths: the lowest-ranked go first (trimColumns),
 * until the rest fit or only the title, the kept columns (`keptColumns`), the warning date and the
 * status are left; then the name column (to the line under the first column) and the warning date
 * go too, when the status would still be cut. What is left over is shared out, so the widths fill
 * `width` exactly (an infinite width shares nothing).
 */
export function fitColumns(
  ranked: readonly FieldMeta[],
  width: number,
  head: (f: FieldMeta) => string,
  state?: string,
  kept?: readonly FieldMeta[],
  name?: FieldMeta,
): { cols: FieldMeta[]; widths: number[] } {
  const widthsOf = (cs: readonly FieldMeta[]) => cs.map((f, i) => columnWidth(f, head(f), i === 0));
  let cols = [...ranked];
  let widths = widthsOf(cols);
  const total = () => widths.reduce((a, b) => a + b, SELECT_WIDTH);
  while (total() > width && droppable(cols, state, kept, name) > 0) {
    cols = trimColumns(cols, 1, state, kept, name);
    widths = widthsOf(cols);
  }
  // Still too wide with only the title, the amount and the status left (a record panel beside the
  // list): the title gives up the excess, down to a floor, so the status is not cut at the edge,
  // and then the name column does.
  const squeeze = () => {
    for (const i of [0, name ? cols.indexOf(name) : -1]) {
      const over = Number.isFinite(width) ? Math.ceil(total() - width) : 0;
      if (over > 0 && i >= 0 && widths.length > 1)
        widths[i] = Math.max(Math.min(TITLE_FLOOR, widths[i]!), widths[i]! - over);
    }
  };
  squeeze();
  // Still too wide: the name column goes, and the line under the first column says it (ListView),
  // so the status is not cut at the edge (a record panel beside the list at 1280).
  const under = !!name && cols.indexOf(name) > 0 && total() > width;
  if (under) {
    cols = cols.filter((f) => f !== name);
    widths = widthsOf(cols);
    squeeze();
  }
  // A warning date that still pushes the status off the edge goes as well (U210).
  const date = keptDate(cols);
  if (date && date !== cols[0] && total() > width) {
    cols = cols.filter((f) => f !== date);
    widths = widthsOf(cols);
    squeeze();
  }
  const named = name ? cols.indexOf(name) : -1;
  // Room left over: the column that names the row (`name`, else a first column of words or with
  // the name under it) takes a third (at most 320 px more); the rest goes to the columns of words
  // (names, subjects, refs) in proportion, else to every column, so a short number ("MO-0018")
  // never gets the room a description needs.
  const extra = Number.isFinite(width) ? Math.floor(width - total()) : 0;
  if (extra > 0 && widths.length) {
    const title = named >= 0 ? named : under || wordy(cols[0]!) ? 0 : -1;
    const titleTakes = widths.length > 1 && title >= 0;
    // A name column shares the rest too, so that it is wider than the refs beside it.
    const takers = cols.map((f, i) => (i > 0 || title !== 0) && wordy(f));
    const anyTaker = takers.some(Boolean);
    // Beside numbers and a status only, the title takes it all: a number or a badge does not grow
    // with its column, a name does (R7).
    const toTitle =
      widths.length === 1 || (titleTakes && !anyTaker)
        ? extra
        : titleTakes
          ? Math.min(Math.floor(extra / 3), 320)
          : 0;
    const rest = extra - toTitle;
    const share = (i: number) => (anyTaker ? takers[i] : i > 0 || !titleTakes);
    const pool = widths.reduce((a, w, i) => a + (share(i) ? w : 0), 0);
    widths = widths.map(
      (w, i) =>
        w +
        (i === Math.max(title, 0) ? toTitle : 0) +
        (share(i) && pool ? Math.floor((rest * w) / pool) : 0),
    );
  }
  return { cols, widths };
}

/** Whether a cell may turn into an input: not a number the server gives, a computed or read-only field. */
export function editableField(f: FieldMeta): boolean {
  if (f.computed || f.sequence || f.readonly) return false;
  return f.kind !== "image" && f.kind !== "file";
}

/** A masked value (`IBAN_3`): the person sees a placeholder, never the value, so it is not edited. */
export const isMaskedValue = (v: unknown) =>
  typeof v === "string" && /^[A-Z][A-Z0-9]*_\d+$/.test(v);

/** States after which a deadline no longer matters. */
const SETTLED = new Set(["archived", "superseded", "discarded", "reversed"]);
/**
 * Words a package colours `neutral` to say that a record is over, neither well nor badly: a
 * cancelled order, a closed ticket, a retired vehicle. Without the colour the word alone does not
 * say it: a trip that has "ended" still waits to be sent.
 */
const OVER = new Set([
  "cancelled",
  "canceled",
  "closed",
  "ended",
  "expired",
  "offboarded",
  "refunded",
  "retired",
  "spam",
  "withdrawn",
]);

/** Whether a record in state `s` of status `state` is over, whatever a step could bring back. */
export function isSettled(state: FieldMeta, s: string): boolean {
  return SETTLED.has(s) || (state.ui?.tones?.[s] === "neutral" && OVER.has(s));
}

/**
 * Ok states that mean "in force", not "finished": a date the field marks with
 * `ui.warn_before_days` (an expiring permit of an active employee, a published document's end)
 * keeps its warning in them.
 */
const IN_FORCE = new Set(["active", "running", "published", "available", "connected"]);

/**
 * Whether a record's date `f` still counts: a record whose status is settled (done, paid,
 * cancelled, expired, archived) has no deadline left; a record in force (active, published) keeps
 * it when the field declares `ui.warn_before_days`. Never a question of what a person may do, so
 * that a list, a board and the ready-made filters answer alike for everyone.
 */
export function stillDue(model: ModelMeta, f: FieldMeta, row: Row): boolean {
  const state = stateFieldOf(model);
  if (!state) return true;
  const s = String(row[state.name] ?? "");
  const tone = toneOf(state, s, model);
  const inForce = tone === "ok" && IN_FORCE.has(s) && f.ui?.warn_before_days != null;
  return !((tone === "ok" && !inForce) || tone === "bad" || isSettled(state, s));
}

/** The statuses in which the date `f` still counts (`stillDue`); null for a model without one. */
export function dueStates(model: ModelMeta, f: FieldMeta): string[] | null {
  const state = stateFieldOf(model);
  if (!state?.options) return null;
  return state.options.filter((s) => stillDue(model, f, { id: "", [state.name]: s } as Row));
}

/**
 * Whether a due-like date is past (`past`), close (`soon`: within `ui.warn_before_days`, default
 * 7 days), or neither; never on a record whose date no longer counts (`stillDue`). `today` is
 * `YYYY-MM-DD` in the instance's zone; `now` an instant.
 */
export function dueLevel(
  model: ModelMeta,
  f: FieldMeta,
  row: Row,
  today: string,
  now: string = new Date().toISOString(),
): "past" | "soon" | null {
  if (!isDueLike(f)) return null;
  const v = row[f.name];
  if (isEmpty(v) || typeof v !== "string" || !stillDue(model, f, row)) return null;
  const days = f.ui?.warn_before_days ?? 7;
  if (f.kind === "datetime") {
    if (v < now) return "past";
    const soon = new Date(Date.parse(now) + days * 86_400_000).toISOString();
    return v <= soon ? "soon" : null;
  }
  const day = v.slice(0, 10);
  if (day < today) return "past";
  return day <= addDays(today, days) ? "soon" : null;
}

function addDays(day: string, n: number): string {
  const d = new Date(`${day}T00:00:00Z`);
  d.setUTCDate(d.getUTCDate() + n);
  return d.toISOString().slice(0, 10);
}

/**
 * The order the list is in: the person's sort when they chose one, else the model's default order
 * (`ui.order`, else the main date newest first, the number highest first, the id newest first).
 * Fields the person cannot read are left out; "id" always can be.
 */
export function effectiveOrder(
  model: ModelMeta,
  fields: readonly FieldMeta[],
  sort: Sort | undefined,
): ServerOrder[] {
  const f = sort && fields.find((x) => x.name === sort.f);
  if (sort && (!f || canSortBy(f))) return [{ field: sort.f, dir: sort.dir }];
  return listOrder(model, fields);
}

/** The kinds with no order: a picture, a file, and the json value and list of texts of D104. */
const UNSORTABLE = new Set<FieldMeta["kind"]>(["image", "file", "json", "text_list"]);

/**
 * Whether the list may be sorted by a field: never by a picture or a file (#89), a json value or a
 * list of texts (D104), nor by a field this caller does not read in clear (`masked` in the
 * metadata: an agent and personal data or a sensitive class) or a secret; the server refuses those
 * sorts (R13). A person sorts by personal data.
 */
export const canSortBy = (f: FieldMeta): boolean =>
  !UNSORTABLE.has(f.kind) && !f.masked && f.class !== "secret";

/**
 * The default order of a list, restricted to the fields this person can read and the server can
 * sort. presentation.ts `defaultOrder` decides (`ui.order`, the main date, the number, the id);
 * where it has nothing but the id, a model without a workflow and without a date is master data
 * (contacts, products, accounts, warehouses) and is listed by its code, else by its name, as people
 * look such lists up; records with a workflow stay newest first.
 */
export function listOrder(model: ModelMeta, fields: readonly FieldMeta[]): ServerOrder[] {
  const sortable = (f: FieldMeta) => f.kind !== "ref" && canSortBy(f);
  const ok = (name: string) => name === "id" || fields.some((f) => f.name === name && sortable(f));
  const base = defaultOrder(model);
  const onlyId = !model.ui?.order && base.length === 1 && base[0]?.field === "id";
  // A model with any date (journal items have a due date) is not looked up by name.
  const dated = model.fields.some((f) => f.kind === "date" || f.kind === "datetime");
  if (onlyId) {
    if (isMasterData(model) && !dated) {
      const text = (n: string) =>
        fields.find((f) => f.name === n && f.kind === "text" && sortable(f));
      const by =
        text("code") ??
        titleFieldsOf(model)
          .map(text)
          .find((f) => !!f);
      if (by) return [{ field: by.name, dir: "asc" }];
    }
  }
  const out = base.filter((o) => ok(o.field));
  return out.length ? out : [{ field: "id", dir: "desc" }];
}

/**
 * The next sort when a column head is clicked. Without a sort of their own the list is in its
 * default order, so the first click on the default column turns that order round; after that a
 * column goes ascending, descending, and back to the default.
 */
export function nextSort(
  current: Sort | undefined,
  field: string,
  fallback: readonly ServerOrder[],
): Sort | undefined {
  if (!current) {
    const d = fallback[0];
    if (d && d.field === field) return { f: field, dir: d.dir === "asc" ? "desc" : "asc" };
    return { f: field, dir: "asc" };
  }
  if (current.f !== field) return { f: field, dir: "asc" };
  return current.dir === "asc" ? { f: field, dir: "desc" } : undefined;
}
