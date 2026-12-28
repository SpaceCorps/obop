// How the record form is laid out (lane L5 of the UI plan, 2.6): its sections, the key figures of
// the header, the lock of a frozen record and whether the record opens as a full page. Pure
// functions over `/api/meta` and a row, so they are tested without a browser. Each reads the D95
// hint first (`ui.section`, `guard`, `children`, `readonly`, action `ui`) and falls back to a
// heuristic, because no server sends the hints yet.
import { getLang, labelFor, msgx, t, tx } from "@obop/ui";
import { fixedOnceCreated, type Command, type FieldMeta, type ModelMeta, type Row } from "./api.ts";
import { isEmpty, optionLabel } from "./format.ts";
import { actionTitle, guardMessage } from "./labels.ts";
import { childrenOf, titleFieldsOf, toneOf, type MetaIndex } from "./presentation.ts";
import { actionsOn } from "./workflow.ts";

/** A group of fields on the form. */
export type FormSection = {
  /** Stable for React and for the person's open or closed choice. */
  key: string;
  /** The heading; empty for the one section of a short form. */
  label: string;
  fields: FieldMeta[];
  /** Drawn closed until opened (an empty optional group, system values, sensitive data). */
  collapsed: boolean;
  /** Some field of the section holds personal data: one note for the section. */
  personal: boolean;
  /** A section the package declares: its fields keep their order, files too (U156). */
  declared?: boolean;
};

/**
 * A section once drawn open stays open for the record (#105): emptying the last filled field of a
 * group (turning Active off) must not fold the group and hide the control just used. `seen` holds
 * the keys drawn open so far for this record and is updated.
 */
export function keepShown(sections: FormSection[], seen: Set<string>): FormSection[] {
  const out = sections.map((s) =>
    s.collapsed && seen.has(s.key) ? { ...s, collapsed: false } : s,
  );
  for (const s of out) if (!s.collapsed) seen.add(s.key);
  return out;
}

/** A field the person never writes: the server computes, numbers or sets it. */
export const serverSet = (f: FieldMeta): boolean => !!(f.computed || f.sequence || f.readonly);

/** The name prefixes that make a group of their own ("site_street", "site_city"). */
const PREFIXES: [RegExp, () => string][] = [
  [/^site_/, () => t("Site")],
  [/^requester_/, () => t("Requester")],
  [/^attendee_/, () => t("Attendee")],
  [/^signed_|^signer_/, () => t("Signature")],
  [/^seo_/, () => t("Search engines")],
];

/** A form this short is drawn as one group without headings. */
const SHORT_FORM = 8;

type Bucket = "main" | "amounts" | "details" | "notes" | "private" | "sensitive" | "system";

function bucketOf(f: FieldMeta, title: ReadonlySet<string>): Bucket {
  if (f.class === "special_category") return "sensitive";
  if (f.class === "confidential_hr" || (f.class === "financial" && f.kind !== "money"))
    return "private";
  if (f.sequence || f.readonly) return "system";
  if (f.kind === "money" || (f.kind === "decimal" && f.computed)) return "amounts";
  if (f.computed) return "system";
  if (f.kind === "longtext" && !title.has(f.name)) return "notes";
  if (
    title.has(f.name) ||
    f.kind === "ref" ||
    f.kind === "date" ||
    f.kind === "datetime" ||
    f.kind === "select" ||
    f.required
  )
    return "main";
  return "details";
}

const BUCKET_LABEL: Record<Bucket, () => string> = {
  main: () => t("Main"),
  amounts: () => t("Amounts"),
  details: () => t("Details"),
  notes: () => t("Notes"),
  private: () => t("Private"),
  sensitive: () => t("Sensitive"),
  system: () => t("Set by the system"),
};
const BUCKET_ORDER: Bucket[] = [
  "main",
  "amounts",
  "details",
  "notes",
  "private",
  "sensitive",
  "system",
];

/** The fields an action asks for when it runs (`ui.needs`): they wait under More on a new record. */
export function laterFields(model: ModelMeta): Set<string> {
  const out = new Set<string>();
  for (const a of model.actions) for (const n of a.ui?.needs ?? []) out.add(n);
  return out;
}

export type SectionCtx = {
  creating: boolean;
  row: Row | null;
  /** The state the record is in (the initial one for a new record), for `show_in`. */
  state?: string;
  /** The value the form holds now, to tell an empty group from a filled one. */
  filled: (f: FieldMeta) => boolean;
  /** The record has lines, which the form draws before its notes (FormBody.tsx). */
  lines?: boolean;
};

/**
 * The section labels of the built-in modules (Mileage), message ids in the context `section`, so
 * the catalogue has them; `sectionsOf` shows every manifest section with `tx("section", label)`
 * and a label without a translation stays English.
 */
export const BUILT_IN_SECTIONS = [
  msgx("section", "Trip"),
  msgx("section", "Review"),
  msgx("section", "Discard"),
  msgx("section", "Recorded by the app"),
];

/**
 * The sections of the form, in order. `ui.section` hints come first (a section with `show_in`
 * only in those states); every field they do not name goes to the fallback groups: Main (title,
 * refs, selects, dates, required), Amounts (money), groups by name prefix (site_, requester_,
 * attendee_, signed_, seo_), Details, Notes (long text), Private (HR and financial details),
 * Sensitive (special category, closed) and Set by the system (numbers, read-only and computed
 * values, closed). A form of fewer than eight fields is one group without a heading. On a saved
 * record an optional group whose fields are all empty is closed; on a new record the groups are
 * open, and the fields an action asks for later wait in a closed More group.
 */
export function sectionsOf(model: ModelMeta, fields: FieldMeta[], c: SectionCtx): FormSection[] {
  const byName = new Map(fields.map((f) => [f.name, f]));
  const used = new Set<string>();
  const out: FormSection[] = [];
  const personal = (fs: FieldMeta[]) => fs.some((f) => f.personal_data);
  // A new record is being filled in: its groups stay open. A saved one folds what is empty.
  const closedWhenEmpty = (fs: FieldMeta[]) => !c.creating && !fs.some(c.filled);

  let notices = 0;
  for (const [i, s] of (model.ui?.section ?? []).entries()) {
    const fs = s.fields.map((n) => byName.get(n)).filter((f): f is FieldMeta => !!f);
    fs.forEach((f) => used.add(f.name));
    if (s.show_in && c.state !== undefined && !s.show_in.includes(c.state)) continue;
    if (fs.length === 0) continue;
    // A notice of the server's (why an entry came back, why a claim was refused) is a group only
    // once it says something, and stays above the record's main group (U231).
    const notice = !!s.show_in && fs.every(serverSet);
    if (notice && !c.creating) {
      if (!fs.some(c.filled)) continue;
      if (out.length === notices) notices += 1;
    }
    out.push({
      key: `hint-${i}`,
      // The package's own translation (R17), else the catalogue of the built-in modules.
      label: labelFor({ labels: s.labels ?? {} }, getLang(), tx("section", s.label)),
      fields: fs,
      collapsed: !!s.collapsed || (i > 0 && closedWhenEmpty(fs)),
      personal: personal(fs),
      declared: true,
    });
  }

  const hinted = out.length;
  const rest = fields.filter((f) => !used.has(f.name));
  const later = c.creating ? laterFields(model) : new Set<string>();
  const now = rest.filter((f) => !later.has(f.name) || f.required);
  const waiting = rest.filter((f) => later.has(f.name) && !f.required);

  const title = new Set(titleFieldsOf(model));
  // A notice says something about the record; it does not change how the rest is laid out.
  if (out.length === notices && now.length < SHORT_FORM) {
    // Where lines follow, a long text still gets the group Notes, which comes after them.
    const notes = c.lines ? now.filter((f) => bucketOf(f, title) === "notes") : [];
    const all = now.filter((f) => !notes.includes(f));
    if (all.length)
      out.push({ key: "all", label: "", fields: all, collapsed: false, personal: personal(all) });
    if (notes.length)
      out.push({
        key: "notes",
        label: BUCKET_LABEL.notes(),
        fields: notes,
        collapsed: false,
        personal: personal(notes),
      });
  } else {
    const groups = new Map<string, { label: string; fields: FieldMeta[]; bucket?: Bucket }>();
    for (const f of now) {
      const pre = PREFIXES.find(([re]) => re.test(f.name));
      const b = bucketOf(f, title);
      const key = pre && b !== "sensitive" && b !== "private" ? `pre-${pre[0].source}` : b;
      const g = groups.get(key) ?? {
        label: pre && key.startsWith("pre-") ? pre[1]() : BUCKET_LABEL[b](),
        fields: [],
        ...(key.startsWith("pre-") ? {} : { bucket: b }),
      };
      g.fields.push(f);
      groups.set(key, g);
    }
    const order = [
      ...BUCKET_ORDER.slice(0, 2),
      ...[...groups.keys()].filter((k) => k.startsWith("pre-")),
      ...BUCKET_ORDER.slice(2),
    ];
    for (const key of order) {
      const g = groups.get(key);
      if (!g) continue;
      const first = out.length === 0;
      out.push({
        key,
        label: g.label,
        fields: g.fields,
        collapsed:
          g.bucket === "system" ||
          g.bucket === "sensitive" ||
          (!first && g.bucket !== "main" && closedWhenEmpty(g.fields)),
        personal: personal(g.fields),
      });
    }
  }
  // The record's name and what it is about come first: a Main group the hints left out (the
  // customer and plan of a subscription, the till of a session) goes before the hinted sections.
  const main = out.findIndex((x, i) => i >= hinted && x.key === "main");
  if (hinted > 0 && main > 0) {
    const m = out[main]!;
    if (m.fields.some((f) => title.has(f.name) || (f.required && f.kind === "ref"))) {
      out.splice(main, 1);
      out.splice(notices, 0, { ...m, collapsed: false });
    }
  }
  if (waiting.length)
    out.push({
      key: "later",
      label: t("More"),
      fields: waiting,
      collapsed: true,
      personal: personal(waiting),
    });
  return out;
}

// ---- the header ---------------------------------------------------------------------------------

const TOTAL =
  /^(amount_)?total(_minor)?$|^(grand_total|amount|balance|amount_due|residual)(_minor)?$/;

/**
 * The money a header shows on the right: computed amounts and fields named like a total, at most
 * three, in declaration order (Untaxed, Tax, Total). Only fields with a value.
 */
export function keyFigures(model: ModelMeta, fields: FieldMeta[], row: Row | null): FieldMeta[] {
  if (!row) return [];
  return fields
    .filter((f) => f.kind === "money" && (f.computed || TOTAL.test(f.name)))
    .filter((f) => !isEmpty(row[f.name]))
    .slice(-3);
}

/** The figure the header leads with: the model's card sum, else its total, else the last one. */
export function headlineFigure(model: ModelMeta, figures: FieldMeta[]): FieldMeta | undefined {
  return (
    figures.find((f) => f.name === model.ui?.card_sum) ??
    figures.findLast((f) => TOTAL.test(f.name)) ??
    figures.at(-1)
  );
}

/** The image a header shows as the record's picture, when the model has one. */
export function avatarField(fields: FieldMeta[]): FieldMeta | undefined {
  return fields.find((f) => f.kind === "image" && f.class !== "special_category");
}

/** States that end a record's way beside the line whatever their tone. */
const ENDS = new Set(
  "cancelled canceled refunded reversed expired discarded superseded spam voided refused rejected no_show".split(
    " ",
  ),
);

/**
 * The steps of a status bar. An end beside the line (Cancelled, Lost, Refused: a bad tone, a telling
 * name, or only dangerous actions lead there) is no step to reach: it is drawn for the record that
 * is in it, after the states of the shortest way of the actions there (U104), so that no state the
 * record never had is ticked. The first state is always a step.
 */
export function stepsOf(model: ModelMeta, f: FieldMeta, current: string): string[] {
  const options = f.options ?? [];
  const moves = actionsOn(model, f.name);
  const end = (o: string) => {
    const into = moves.filter((m) => m.to === o);
    const aside = into.length > 0 && into.every((m) => m.ui?.danger || m.ui?.group === "cancel");
    return toneOf(f, o, model) === "bad" || ENDS.has(o) || aside;
  };
  const line = options.filter((o, i) => i === 0 || !end(o));
  if (line.includes(current) || !options.includes(current)) return line;
  const first = options[0]!;
  const ways = new Map([[first, [first]]]);
  // A map also visits what is added to it while it is walked: shortest ways first.
  for (const [at, way] of ways)
    for (const m of moves)
      if (m.to && !ways.has(m.to) && (!m.from || m.from === at)) ways.set(m.to, [...way, m.to]);
  return ways.get(current) ?? [first, current];
}

// ---- locks --------------------------------------------------------------------------------------

export type Lock = {
  /** Why it is frozen, for the banner. */
  message: string;
  /** The fields that may still change (`guard.mutable_fields`). */
  mutable: ReadonlySet<string>;
  /** The actions that lead out of it (`guard.exit_to`), by command id. */
  exits: ReadonlySet<string>;
};

/**
 * Whether a saved record is frozen (D77 `guard` as D95 sends it): `immutable_when` matches the
 * record, or the model is append only. The server enforces it; this only draws it.
 */
export function lockOf(model: ModelMeta, row: Row | null): Lock | null {
  const g = model.guard;
  if (!g || !row) return null;
  const w = g.immutable_when;
  const field = w ? model.fields.find((f) => f.name === w.field) : undefined;
  const hit = w && w.values.includes(String(row[w.field] ?? ""));
  if (!hit && !g.append_only && !fixedOnceCreated(g)) return null;
  const message =
    guardMessage(g) ??
    (hit && w
      ? t("This record is {state} and can no longer be changed.", {
          state: optionLabel(String(row[w.field] ?? ""), field),
        })
      : fixedOnceCreated(g)
        ? t("Once saved, only some fields of this record can change.")
        : t("Records of this kind are kept as written and can no longer be changed."));
  return {
    message,
    mutable: new Set(g.mutable_fields ?? []),
    exits: new Set((g.exit_to ?? []).map((x) => `${model.name}.${x.action}`)),
  };
}

/** Whether `guard.no_delete_when` (or the lock) keeps the record from being deleted. */
export function deleteBlocked(model: ModelMeta, row: Row | null): boolean {
  const g = model.guard;
  if (!g || !row) return false;
  const w = g.no_delete_when ?? g.immutable_when;
  if (w && w.values.includes(String(row[w.field] ?? ""))) return true;
  return !!g.append_only;
}

// ---- the page -----------------------------------------------------------------------------------

/** The size from which a record opens as a page instead of the side panel. */
const MANY_FIELDS = 14;

/** Whether a record of `model` opens as a full page: it has lines, or more than 14 fields. */
export function prefersFullPage(model: ModelMeta, index: MetaIndex): boolean {
  return (
    childrenOf(model, index).some((c) => c.shape !== "translations") ||
    model.fields.length > MANY_FIELDS
  );
}

// ---- actions ------------------------------------------------------------------------------------

/** Action labels that read like a button of the panel itself. */
const CLASHES = new Set(["close", "cancel", "delete", "save", "discard", "open", "back", "done"]);

/**
 * The label of an action button. One that reads like a button of the panel ("Close", "Cancel")
 * gets the model's name: "Close ticket", "Cancel order".
 */
export function actionLabelFor(a: Command, noun: string): string {
  const label = actionTitle(a);
  const short = a.id.slice(a.id.indexOf(".") + 1);
  // Only a bare verb gets the noun: "Close session" and "Cancel subscription" already have one.
  const bare = !/\s/.test(label.trim()) && !label.toLowerCase().includes(noun.toLowerCase());
  return CLASHES.has(short) && bare ? t("{action} {noun}", { action: label, noun }) : label;
}

/**
 * The values a copy of a record starts with: everything the person may write, without what the
 * server sets, governed states, unique values and files.
 */
export function copyValues(
  model: ModelMeta,
  fields: FieldMeta[],
  row: Row,
  governed: (f: FieldMeta) => boolean,
  /** `suffix: false` for a line: it keeps its words, only the document is a "(copy)". */
  { suffix = true }: { suffix?: boolean } = {},
): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const f of fields) {
    if (serverSet(f) || governed(f) || f.unique || f.kind === "file") continue;
    if (f.class === "secret" || isEmpty(row[f.name])) continue;
    // A date that starts with today starts so in the copy too (U209).
    if (typeof f.default === "string" && /^today(\+\d+)?$/.test(f.default)) continue;
    out[f.name] = row[f.name];
  }
  // A copy of "Website relaunch" reads "Website relaunch (copy)" where the title is free text.
  for (const n of suffix ? titleFieldsOf(model) : []) {
    const f = fields.find((x) => x.name === n);
    if (f && f.kind === "text" && typeof out[n] === "string")
      out[n] = t("{name} (copy)", { name: out[n] as string });
  }
  return out;
}

/** The refs an action's answer set (a draft invoice it made), as links to offer. */
export function createdRefs(
  model: ModelMeta,
  before: Row,
  after: Record<string, unknown> | null | undefined,
): FieldMeta[] {
  if (!after || typeof after !== "object") return [];
  return model.fields.filter(
    (f) =>
      f.kind === "ref" &&
      !!f.to &&
      f.name in after &&
      !isEmpty(after[f.name]) &&
      after[f.name] !== before[f.name],
  );
}
