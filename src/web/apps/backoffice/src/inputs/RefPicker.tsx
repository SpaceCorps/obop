// The picker of a ref field (plan 2.7 item 1): a combobox over the target model's records. The
// list floats in the top layer and flips above the input when there is no room below; exactly one
// option is highlighted. It matches every search field of the target and shows a grey second line;
// records with `active = false` are hidden unless one is the current value, and `ref_filter` (or
// the shared-scope rule of form.ts) narrows what is offered. A target of more than 200 records is
// searched on the server. 'Create "x"' makes a record from the typed name; "Create and edit…"
// opens the target's full form above and picks what it saved. Picking applies `fill_from`.
import {
  createContext,
  lazy,
  Suspense,
  useContext,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type MouseEvent as ReactMouseEvent,
} from "react";
import { flushSync } from "react-dom";
import { compareText, Dialog, fmt, getCurrency, inSentence, t } from "@obop/ui";
import {
  ACTION_ONLY_MODELS,
  call,
  search,
  type FieldMeta,
  type ModelMeta,
  type Row,
  type ServerFilter,
} from "../api.ts";
import { notifySent } from "../approvals/sent.ts";
import { pluralTitle } from "../plural.ts";
import { sortRows } from "../query.ts";
import { listOrder } from "../views/listLayout.ts";
import { labelField, useData, useRows } from "../data.tsx";
import { toEdit, type Edit } from "../edit.ts";
import { isEmpty, visibleFields } from "../format.ts";
import { fieldTitle, modelTitle } from "../labels.ts";
import { foreignCurrency } from "../lines.ts";
import { isGoverned } from "../workflow.ts";
import { useRecord } from "../useServer.ts";
import {
  newDefaults,
  pickerSecondLine,
  searchFieldsOf,
  titleFieldsOf,
  titleOf,
  type PresentCtx,
} from "../presentation.ts";
import { nav } from "../route.ts";
import { serverMessage } from "../serverMessage.ts";
import { Icon } from "../ui.tsx";
import { FollowsValue } from "./common.ts";
import {
  fillsFor,
  fillValues,
  meets,
  refConditions,
  useFieldForm,
  withSlug,
  type Fill,
  type RefCond,
} from "./form.ts";
import { useAnchored } from "./popover.ts";
import { byName, existing, searchWord } from "./refFind.ts";

const RecordPanel = lazy(() =>
  import("../RecordPanel.tsx").then((m) => ({ default: m.RecordPanel })),
);

/** Above this many records the picker asks the server instead of filtering in the browser. */
export const SERVER_SEARCH_ABOVE = 200;
const SHOWN = 50;
type Option = { id: string; title: string; second: string; rank: number };
const SERVER_LIMIT = 20;

export type RefPickerProps = {
  field: FieldMeta;
  value: Edit;
  onChange: (v: Edit) => void;
  readOnly?: boolean;
  id?: string;
  autoFocus?: boolean;
  invalid?: boolean;
  describedBy?: string;
  onKeyDown?: (e: KeyboardEvent) => void;
  compact?: boolean;
  /** The record's currency, for the amounts that picking fills in. */
  currency?: string;
  /**
   * Outside a record form (a board's quick card): the typed text that picks no record yet, and
   * where to keep it (U194). A record form does this through its FieldFormApi.
   */
  kept?: string;
  onKeep?: (text: string | null) => void;
};

type Item =
  | { kind: "none" }
  | { kind: "rec"; id: string; title: string; second: string }
  | { kind: "create"; text: string }
  | { kind: "edit"; text: string };

/** Lower case without accents, for matching what was typed. */
const fold = (s: string) =>
  s
    .normalize("NFKD")
    .replace(/[̀-ͯ]/g, "")
    .toLowerCase();

/** The text a record is found by: its title, its search fields and its second line. */
function haystack(target: ModelMeta, row: Row, title: string, second: string): string {
  const parts = [title, second];
  for (const n of searchFieldsOf(target)) {
    const v = row[n];
    if (typeof v === "string" || typeof v === "number") parts.push(String(v));
  }
  return fold(parts.join(" "));
}

const toServer = (c: RefCond): ServerFilter => ({ field: c.field, op: c.op, value: c.value });

/** How many archived records match what was typed (they are not offered). */
function archivedMatches(
  rows: readonly Row[],
  words: string[],
  target: ModelMeta,
  ctx: PresentCtx,
) {
  if (!words.length) return 0;
  return rows.filter(
    (r) =>
      r.active === false &&
      words.every((w) => haystack(target, r, titleOf(target, r, ctx), "").includes(w)),
  ).length;
}

/**
 * What a person typed before "Create and edit…" opened the full form of a record that is named by
 * a ref (a vendor by its contact): the picker of that ref starts with it as its search (Q20).
 */
const StartQuery = createContext<{ model: string; field: string; text: string } | null>(null);

/** The text field that names a record of `model` (its title), if one does. */
function textTitleOf(model: ModelMeta): string | undefined {
  return titleFieldsOf(model)
    .map((n) => model.fields.find((f) => f.name === n))
    .find((f) => f?.kind === "text" && !f.computed && !f.sequence)?.name;
}

export function RefPicker(p: RefPickerProps) {
  const { field, value, onChange, readOnly } = p;
  const d = useData();
  const form = useFieldForm();
  const to = field.to ?? "";
  const info = d.models.get(to);
  const target = info?.model;
  const moduleId = info?.module.id ?? "";
  const targetTitle = target ? modelTitle(target, moduleId) : to.replace(/_/g, " ");
  const { rows, loaded, total } = useRows(to, !!target);
  const start = useContext(StartQuery);
  const startHere =
    !!start && start.field === field.name && start.model === form?.model.name && !value;
  const [query, setQuery] = useState<string | null>(startHere ? start.text : null);
  const [open, setOpen] = useState(startHere);
  const [active, setActive] = useState(0);
  // Where the highlight was put when the list opened, before the person moved it.
  const began = useRef(0);
  const [showAll, setShowAll] = useState(false);
  const [remote, setRemote] = useState<{ q: string; rows: Row[] } | null>(null);
  const [stacked, setStacked] = useState<Record<string, unknown> | null>(null);
  const [stackedQuery, setStackedQuery] = useState<{
    model: string;
    field: string;
    text: string;
  } | null>(null);
  const [making, setMaking] = useState(false);
  // The record the dialog saved and stays open on, as a line is added to it next (U163).
  const [saved, setSaved] = useState("");
  // What was picked when the dialog opened.
  const before = useRef("");
  // Why the server refused the one-click create: the full form says it (U087).
  const [refusedWith, setRefusedWith] = useState<string | undefined>(undefined);
  // ArrowDown stops once at the last record, so one press too many does not land on "Create".
  const held = useRef(false);
  const listId = useId();
  const box = useRef<HTMLDivElement>(null);
  const input = useRef<HTMLInputElement>(null);
  const pop = useRef<HTMLDivElement>(null);
  const current = String(value);
  // Text typed and left unpicked that the form holds, or whoever gave `onKeep` (U194).
  const keep = p.onKeep ?? (form?.hold && ((text: string | null) => form.hold!(field.name, text)));
  const kept = p.onKeep ? p.kept : form?.held?.(field.name);
  const q = (query ?? kept ?? "").trim();
  // What was typed since the box was last left: the events that leave it run before a render.
  const typed = useRef<string | null>(startHere ? start.text : null);
  const leaveRef = useRef<() => void>(() => {});
  // The focus a form or a question gives its picker on opening keeps the list shut, so the
  // question and its label stay in sight (U199). A cell edited in a list opens at once.
  const quiet = useRef(!!p.autoFocus && !p.compact);

  const ctx: PresentCtx = useMemo(
    () => ({
      refText: d.refText,
      rowOf: (m, id) => d.store.cached(m)?.find((r) => r.id === id),
      modelOf: (m) => d.models.get(m)?.model,
      moduleId,
    }),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [d.refText, d.store, d.models, moduleId, d.version],
  );
  const savedRow = useRecord(to, saved, rows);
  useEffect(() => {
    if (stacked) return void (before.current = current);
    setSaved("");
    setRefusedWith(undefined);
  }, [stacked]);
  const rowById = (id: string): Row | undefined =>
    rows.find((r) => r.id === id) ??
    remote?.rows.find((r) => r.id === id) ??
    // A record made a moment ago is in the store before this render has its rows.
    d.store.cached(to)?.find((r) => r.id === id);
  const titleById = (id: string): string => {
    const r = rowById(id);
    return r && target ? titleOf(target, r, ctx) : d.refText(to, id);
  };

  const peek = (name: string) => form?.peek(name);
  const scoped = refConditions(form?.model, field, target, peek);
  const conds = showAll && scoped.scope.length ? [] : scoped.conds;
  const hasActive = !!target?.fields.some((f) => f.name === "active" && f.kind === "bool");
  const serverMode = loaded && (total > SERVER_SEARCH_ABOVE || total > rows.length);

  // A big model is searched on the server, a little after the last key.
  useEffect(() => {
    if (!open || !serverMode || !target || !q) return;
    let live = true;
    const timer = setTimeout(() => {
      const extra = [
        ...conds.map(toServer),
        ...(hasActive ? [{ field: "active", op: "ne", value: false } as ServerFilter] : []),
      ];
      const fields = searchFieldsOf(target).slice(0, 3);
      void Promise.all(
        fields.map((f) =>
          search(d.token, to, {
            filter: [{ field: f, op: "contains", value: q }, ...extra],
            limit: SERVER_LIMIT,
          }),
        ),
      ).then((answers) => {
        if (!live) return;
        const seen = new Set<string>();
        const out: Row[] = [];
        for (const a of answers)
          if (!("error" in a))
            for (const r of a.rows)
              if (!seen.has(r.id)) {
                seen.add(r.id);
                out.push(r);
              }
        setRemote({ q, rows: out.slice(0, SERVER_LIMIT) });
      });
    }, 200);
    return () => {
      live = false;
      clearTimeout(timer);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, serverMode, q, to, JSON.stringify(conds), hasActive]);

  // What is offered, and how many there are in all: a long list shows the first `SHOWN` (U132).
  const [options, count] = useMemo((): [Option[], number] => {
    if (!target) return [[], 0];
    const words = fold(q).split(/\s+/).filter(Boolean);
    const pool = serverMode && q ? (remote?.q === q ? remote.rows : []) : rows;
    const out: Option[] = [];
    for (const r of pool) {
      if (hasActive && r.active === false && r.id !== current) continue;
      if (!meets(r, conds) && r.id !== current) continue;
      const title = titleOf(target, r, ctx);
      const second = pickerSecondLine(target, r, ctx);
      if (words.length && !(serverMode && q)) {
        const hay = haystack(target, r, title, second);
        if (!words.every((w) => hay.includes(w))) continue;
      }
      const ft = fold(title);
      const rank = !words.length ? 0 : ft.startsWith(fold(q)) ? 0 : ft.includes(words[0]!) ? 1 : 2;
      out.push({ id: r.id, title, second, rank });
    }
    if (words.length) out.sort((a, b) => a.rank - b.rank || compareText(a.title, b.title));
    else sortAsItsList(out, pool);
    const shown = out.slice(0, SHOWN);
    const chosen = out.find((o) => o.id === current);
    if (chosen && !shown.includes(chosen)) shown[SHOWN - 1] = chosen;
    // Where the server searches, only part of the list is here: its own count says how long it is.
    const whole = serverMode && !q && !conds.length ? Math.max(total, out.length) : out.length;
    return [shown, serverMode && q ? shown.length : whole];

    /** The order the list of these records has, and by title where that is only by id. */
    function sortAsItsList(out: Option[], pool: Row[]) {
      const fields = visibleFields(target!.fields);
      const order = listOrder(target!, fields);
      if (order.length === 1 && order[0]!.field === "id")
        return out.sort((a, b) => compareText(a.title, b.title));
      const at = new Map(
        sortRows(pool, undefined, fields, d.lookup, order).map((r, i) => [r.id, i]),
      );
      return out.sort((a, b) => at.get(a.id)! - at.get(b.id)!);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [
    rows,
    remote,
    q,
    target,
    ctx,
    current,
    JSON.stringify(conds),
    serverMode,
    hasActive,
    d.lang,
    d.locale,
  ]);

  const archived = useMemo(
    () =>
      hasActive && target && !serverMode
        ? archivedMatches(rows, fold(q).split(/\s+/).filter(Boolean), target, ctx)
        : 0,
    [hasActive, target, serverMode, rows, q, ctx, d.lang],
  );

  const titleFields = target
    ? titleFieldsOf(target).map((n) => target.fields.find((f) => f.name === n))
    : [];
  // A record named by one ref and nothing else (a vendor is its contact): the typed name is the
  // name of that record, made or found first, never another text field of this one ("Our customer
  // number"). A title of several parts (a stock item is a product at a location) makes nothing.
  const viaRef = (() => {
    const f = titleFields[0];
    if (!target || titleFields.length !== 1 || f?.kind !== "ref" || !f.to) return undefined;
    const other = d.models.get(f.to)?.model;
    const name = other ? textTitleOf(other) : undefined;
    return other?.can_create && name ? { field: f.name, to: f.to, name } : undefined;
  })();
  // A boolean for the list below: the object above is new on every render, and a list that
  // changes on every render would reset the highlighted option (Enter would pick nothing).
  const makesRef = !!viaRef;
  const labelName = target
    ? (titleFields.find((f) => f?.kind === "text" && !f.computed && !f.sequence)?.name ??
      (titleFields[0]?.kind === "ref" ? undefined : labelField(target)?.name))
    : undefined;
  const canCreate = !!target?.can_create && !ACTION_ONLY_MODELS.has(to) && !readOnly;
  const exact = options.some((o) => fold(o.title) === fold(q));
  const items: Item[] = useMemo(() => {
    const list: Item[] = [];
    if (!field.required && !q) list.push({ kind: "none" });
    for (const o of options) list.push({ kind: "rec", ...o });
    if (canCreate && q && (labelName || makesRef) && !exact) list.push({ kind: "create", text: q });
    if (canCreate) list.push({ kind: "edit", text: q });
    return list;
  }, [options, q, canCreate, labelName, makesRef, exact, field.required]);

  // One highlighted option: the current value when it is listed, else the first record.
  useEffect(() => {
    if (!open) return;
    const at = items.findIndex((it) => it.kind === "rec" && it.id === current);
    const first = items.findIndex((it) => it.kind === "rec");
    // Typing that matches nothing highlights nothing: Enter never creates a record by surprise;
    // "Create “x”" takes a click or the arrow keys, and ArrowDown waits once at the last record.
    held.current = false;
    began.current = q ? first : at >= 0 ? at : Math.max(0, first);
    setActive(began.current);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, q, items.length]);

  // The value changed under the open list of a list cell (an earlier save landed, someone else's
  // change): the highlight goes with it unless the person moved it, so that Enter does not pick the
  // old one.
  const follows = useContext(FollowsValue);
  useEffect(() => {
    if (!follows || !open || q) return;
    const at = items.findIndex((it) =>
      it.kind === "rec" ? it.id === current : it.kind === "none" && !current,
    );
    if (at < 0) return;
    const was = began.current;
    began.current = at;
    setActive((a) => (a === was ? at : a));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [current]);

  useEffect(() => {
    if (!open) return;
    const on = (e: MouseEvent) => {
      if (box.current && !e.composedPath().includes(box.current)) leaveRef.current();
    };
    addEventListener("mousedown", on);
    return () => removeEventListener("mousedown", on);
  }, [open]);

  useEffect(() => {
    if (!open) return;
    pop.current
      ?.querySelector<HTMLElement>(`[data-index="${active}"]`)
      ?.scrollIntoView?.({ block: "nearest" });
  }, [active, open]);

  // The dialog of "Create and edit…" gives the focus back to this field when it closes, which must
  // not open the list again. This effect runs after that: from then on the focus is the person's.
  const inDialog = useRef(false);
  useEffect(() => {
    inDialog.current = !!stacked;
  }, [stacked]);

  useAnchored(open, input, pop, { maxHeight: 320, minWidth: 240 });

  // The person may not read the records this field points to: say so in words, not with a box
  // for a raw id nobody knows (Q20).
  if (!target)
    return (
      <p id={p.id} className="hint rp-unreadable">
        {current
          ? t("Set, but you may not see the record it points to")
          : t("You may not see these records, so someone who can must choose one")}
      </p>
    );

  /** The list closes and what was typed is dropped: a pick, Escape. */
  function close() {
    typed.current = null;
    keep?.(null);
    shut();
  }

  function shut() {
    setOpen(false);
    setQuery(null);
    setShowAll(false);
  }

  /**
   * The picker is left (focus elsewhere, a press outside, Tab). Typed text picks the record it
   * names (its exact title, else the only match once the search has answered); else the form holds
   * it and saves nothing until a record is chosen (U194). Where nothing holds text (a filter, a
   * cell edited in a list) it is dropped.
   */
  function leave() {
    const text = typed.current?.trim();
    typed.current = null;
    if (text === undefined || !keep) return shut();
    if (!text) return close();
    const exact = options.filter((o) => fold(o.title) === fold(text));
    const answered = loaded && (!serverMode || remote?.q === q);
    const match = exact.length ? exact : answered ? options : [];
    // Not while a record is being made for the text: that one is picked.
    if (match.length === 1 && !making && !stacked) return pick(match[0]!.id);
    keep(text);
    shut();
  }
  leaveRef.current = leave;

  function pick(rid: string) {
    if (form && !form.fillsPicks && rid !== current) {
      const fills = fillsFor(form.model, field, target);
      if (fills.length) {
        const after = rowById(rid);
        const values = fillValues(fills, rowById(current), after, form.peek, (f, v) =>
          toEdit(f, v, p.currency),
        );
        onChange(rid);
        leaveForeign(fills, values, after);
        if (Object.keys(values).length) form.fill(withSlug(form.model, form.peek, values));
      } else onChange(rid);
    } else onChange(rid);
    close();
  }

  /** Amounts are not copied into a record of another currency (D122): the person gives them. */
  function leaveForeign(fills: Fill[], values: Record<string, Edit>, after: Row | undefined) {
    // A currency the same pick fills is the one the amounts are compared with.
    const into = String(values.currency || p.currency || getCurrency());
    const from = foreignCurrency(target, after, into, { ...ctx, instanceCurrency: getCurrency() });
    if (!from) return;
    const own = form!.model.fields.some((x) => x.name === "currency");
    const amounts = fills.filter(
      ({ field: f }) => f.kind === "money" && f.name in values && (own || !!f.ui?.currency_from),
    );
    for (const { field: f } of amounts) {
      if (form!.peek(f.name)) values[f.name] = "";
      else delete values[f.name];
    }
    if (amounts.length)
      d.notify(
        t("The price to copy is in {from}, but this record is in {to}. Enter the price in {to}.", {
          from,
          to: into,
        }),
        "info",
      );
  }

  /** What a new record starts with: the typed name and the scope of the form. */
  function startValues(text: string): Record<string, unknown> {
    const out: Record<string, unknown> = { ...newDefaults(target!) };
    if (labelName && text) out[labelName] = text;
    for (const c of scoped.conds)
      if (c.op === "eq" && target!.fields.some((f) => f.name === c.field)) out[c.field] = c.value;
    return out;
  }

  /**
   * Whether the new record needs a value that neither the typed name nor the form gives: then the
   * full form asks for it, and nothing is sent first (U087, U181).
   */
  function needsMore(start: Record<string, unknown>): boolean {
    return target!.fields.some(
      (f) =>
        f.required &&
        f.name !== viaRef?.field &&
        f.kind !== "bool" &&
        f.default === undefined &&
        isEmpty(start[f.name]) &&
        !f.computed &&
        !f.sequence &&
        !f.readonly &&
        !f.ui?.hidden &&
        !isGoverned(target!, f) &&
        // The server fills it from a record the form has set already.
        !(f.fill_from && !isEmpty(start[f.fill_from.split(".")[0]!])),
    );
  }

  /**
   * The record a ref-named model points at: the one of that name (case and repeated spaces do not
   * count), else a new one. Null when a person must choose: several records have that name, or
   * the search failed; the full form then opens.
   */
  async function refFor(
    text: string,
  ): Promise<{ id: string; found: boolean; name: string } | null> {
    if (!viaRef) return null;
    const asked = 50;
    const found = await search(d.token, viaRef.to, {
      filter: [{ field: viaRef.name, op: "contains", value: searchWord(text) }],
      limit: asked,
    });
    if ("error" in found) return null;
    const hit = byName(found.rows, viaRef.name, text, found.rows.length < asked);
    if (hit.kind === "one") {
      const row = found.rows.find((r) => r.id === hit.id);
      return { id: hit.id, found: true, name: String(row?.[viaRef.name] ?? text) };
    }
    if (hit.kind === "several") {
      d.notify(t("Several records are named “{name}”. Choose one in the form.", { name: text }));
      return null;
    }
    const made = await d.run(`${viaRef.to}.create`, { [viaRef.name]: text });
    if (made.kind === "ok") {
      const id = String((made.value as Row).id ?? "");
      return id ? { id, found: false, name: text } : null;
    }
    if (made.kind === "error") d.notify(serverMessage(made.message), "error");
    return null;
  }

  /**
   * A record of this model that already stands for the found one (the vendor of a contact): an
   * active one is picked, an archived one is restored when the person agrees. True when it was
   * dealt with and nothing is to be made.
   */
  async function reuseFor(refId: string, text: string): Promise<boolean> {
    if (!viaRef) return false;
    const there = await search(d.token, to, {
      filter: [{ field: viaRef.field, op: "eq", value: refId }],
      limit: 5,
    });
    if ("error" in there) return false;
    const old = existing(there.rows);
    if (old.kind === "none") return false;
    if (old.kind === "active") pick(old.id);
    else await restore(old.id, text);
    return true;
  }

  /**
   * A record of the typed name may exist already: a colleague made it after this list was read. One
   * is picked (an archived one is restored when the person agrees); of several none is picked, and
   * the list is read again so they are offered. True when nothing is to be made.
   */
  async function reuseNamed(text: string): Promise<boolean> {
    if (!labelName) return false;
    const found = await search(d.token, to, {
      filter: [
        { field: labelName, op: "contains", value: searchWord(text) },
        ...scoped.conds.map(toServer),
      ],
      limit: SERVER_SEARCH_ABOVE,
    });
    if ("error" in found) return false;
    const inScope = found.rows.filter((r) => meets(r, scoped.conds));
    const active = inScope.filter((r) => r.active !== false);
    const hit = byName(active.length ? active : inScope, labelName, text, true);
    if (hit.kind === "none") return false;
    await d.changed(to);
    if (hit.kind === "one") {
      if (active.length) pick(hit.id);
      else await restore(hit.id, text);
    }
    return true;
  }

  /** Restore the archived record of this name, when the person agrees, and pick it. */
  async function restore(id: string, text: string) {
    const yes = await d.confirm(
      t("“{name}” is an archived {model}. Restore it instead of making a second one?", {
        name: text,
        model: inSentence(targetTitle),
      }),
      t("Restore"),
      t("Cancel"),
    );
    if (!yes) return close();
    const r = await d.run(`${to}.update`, { id, active: true });
    if (r.kind === "ok") {
      d.notify(t("{model} “{name}” restored", { model: targetTitle, name: text }));
      pick(id);
    } else if (r.kind === "error") d.notify(serverMessage(r.message), "error");
    else close();
  }

  async function quickCreate(text: string) {
    if ((!labelName && !viaRef) || making) return;
    const start = startValues(text);
    if (needsMore(start)) return openStacked(text);
    setMaking(true);
    let name = text;
    if (viaRef) {
      const ref = await refFor(text);
      if (!ref) {
        setMaking(false);
        openStacked(text);
        return;
      }
      // The record is named after what was found ("Baumann Bau GmbH", not "baumann  bau gmbh").
      name = ref.name;
      if (ref.found && (await reuseFor(ref.id, name))) {
        setMaking(false);
        return;
      }
      start[viaRef.field] = ref.id;
    } else if (await reuseNamed(text)) {
      setMaking(false);
      return;
    }
    const r = await d.run(`${to}.create`, start);
    setMaking(false);
    if (r.kind === "ok") {
      const id = String((r.value as Row).id ?? "");
      d.notify(t("{model} “{name}” created", { model: targetTitle, name }));
      if (id) pick(id);
    } else if (r.kind === "approval") {
      notifySent(d.notify, r.planId);
      close();
    } else {
      // The server refused: the full form takes it from here and says why.
      setRefusedWith(r.message);
      setStacked(start);
      setOpen(false);
    }
  }

  /**
   * The form of a new record closed without saving: the name that was typed to make it goes with
   * it, so the picker shows what it showed before and an empty new line can still go. A record that
   * was made, and whose last changes are left unsaved, is picked as it is, unless somebody has
   * deleted it meanwhile.
   */
  async function dropStacked() {
    const made = nav.made?.();
    // Its own save on its way decides: it closes the form, or leaves it open with what was refused.
    if (made?.saving) return;
    if (made?.id) {
      const question = t("You have unsaved changes. Leave and discard them?");
      if (made.unsaved && !(await d.confirm(question, t("Leave and discard"), t("Keep editing"))))
        return;
      const r = await call(d.token, `${to}.get`, { id: made.id });
      setStacked(null);
      if (r.kind !== "error" || r.status !== 400) return pick(made.id);
      d.notify(t("This record no longer exists, or you may not see it"), "error");
      return close();
    }
    setStacked(null);
    // Picked when a line was added to it, and deleted since.
    if (saved && made?.gone) pick(before.current);
    else close();
  }

  function openStacked(text: string) {
    setStackedQuery(viaRef && text ? { model: to, field: viaRef.field, text } : null);
    setStacked(startValues(text));
    setOpen(false);
  }

  function choose(it: Item | undefined) {
    if (!it) return;
    if (it.kind === "none") pick("");
    else if (it.kind === "rec") pick(it.id);
    else if (it.kind === "create") void quickCreate(it.text);
    else openStacked(it.text);
  }

  const keys = (e: KeyboardEvent) => {
    if (e.key === "ArrowDown") {
      e.preventDefault();
      const next = items[active + 1];
      const atLastRecord = items[active]?.kind === "rec" && !!next && next.kind !== "rec";
      if (!open) setOpen(true);
      else if (atLastRecord && !held.current) held.current = true;
      else setActive((a) => Math.min(a + 1, items.length - 1));
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      held.current = false;
      setActive((a) => Math.max(a - 1, 0));
    } else if (e.key === "Enter" && open) {
      e.preventDefault();
      e.stopPropagation();
      choose(items[active]);
    } else if (e.key === "Escape" && open) {
      // The list closes; the record panel around it stays open.
      e.preventDefault();
      e.stopPropagation();
      close();
    } else if (e.key === "Tab") {
      leave();
      // A list cell's editor saves and moves on with Tab (InlineEdit): it must see the key too.
      p.onKeyDown?.(e);
    } else if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "s") {
      // Ctrl+S saves the form: the text is picked or held before the save reads it (U194).
      flushSync(leave);
      p.onKeyDown?.(e);
    } else p.onKeyDown?.(e);
  };

  const shown = open && query !== null ? query : (kept ?? (current ? titleById(current) : ""));
  const fieldName = fieldTitle(field);
  const optionId = (i: number) => `${listId}-${i}`;
  const scopeNames = scoped.scope.map((f) => inSentence(fieldTitle(f))).join(", ");

  return (
    <div className={`refpicker${p.compact ? " compact" : ""}`} ref={box}>
      <input
        ref={input}
        id={p.id}
        role="combobox"
        aria-expanded={open}
        aria-controls={listId}
        aria-autocomplete="list"
        aria-activedescendant={open && items[active] ? optionId(active) : undefined}
        aria-invalid={p.invalid || undefined}
        aria-describedby={p.describedBy}
        aria-required={field.required || undefined}
        aria-busy={making || undefined}
        autoFocus={p.autoFocus}
        autoComplete="off"
        spellCheck={false}
        readOnly={readOnly}
        value={shown}
        placeholder={
          loaded ? t("Search {model}…", { model: inSentence(targetTitle) }) : t("Loading…")
        }
        onFocus={(e) => {
          if (quiet.current || e.currentTarget.dataset.quiet) {
            quiet.current = false;
            return e.currentTarget.select();
          }
          if (readOnly) return;
          if (!inDialog.current) setOpen(true);
          e.currentTarget.select();
        }}
        onClick={() => !readOnly && setOpen(true)}
        onBlur={(e) => {
          if (!box.current?.contains(e.relatedTarget as Node | null)) leave();
        }}
        onChange={(e) => {
          typed.current = e.target.value;
          setQuery(e.target.value);
          setOpen(true);
        }}
        onKeyDown={keys}
      />
      {!readOnly && current && (
        <button
          type="button"
          className="icon-btn clear"
          tabIndex={-1}
          aria-label={t("Clear {field}", { field: fieldName })}
          onClick={() => pick("")}
        >
          <Icon name="close" size={12} />
        </button>
      )}
      {open && (
        <div ref={pop} className="rp-pop" popover="manual" data-side="bottom">
          <ul id={listId} role="listbox" aria-label={t("{field} options", { field: fieldName })}>
            {options.length === 0 && (
              <li className="rp-empty" role="presentation">
                {!loaded || (serverMode && q && remote?.q !== q)
                  ? t("Searching…")
                  : !q && target && rows.length === 0
                    ? t("No {model} yet", {
                        model: inSentence(pluralTitle(target, targetTitle)),
                      })
                    : t("No match")}
              </li>
            )}
            {archived > 0 && (
              <li className="rp-empty" role="presentation">
                {archived === 1
                  ? t("1 archived match is not offered")
                  : t("{count} archived matches are not offered", { count: archived })}
              </li>
            )}
            {items.map((it, i) => {
              const props = {
                id: optionId(i),
                "data-index": i,
                role: "option",
                "aria-selected": i === active,
                onMouseEnter: () => {
                  held.current = false;
                  setActive(i);
                },
                onMouseDown: (e: ReactMouseEvent) => {
                  e.preventDefault();
                  choose(it);
                },
              } as const;
              if (it.kind === "none")
                return (
                  <li key="none" {...props} className="rp-none">
                    {t("None")}
                  </li>
                );
              if (it.kind === "rec")
                return (
                  <li key={it.id} {...props} data-current={it.id === current || undefined}>
                    <span className="rp-main">
                      <span className="rp-title">{it.title}</span>
                      {it.second && <span className="rp-second">{it.second}</span>}
                    </span>
                    {it.id === current && <Icon name="check" size={14} />}
                  </li>
                );
              if (it.kind === "create")
                return (
                  <li key="create" {...props} className="rp-action">
                    <Icon name="plus" size={14} />
                    <span>{t("Create “{name}”", { name: it.text })}</span>
                  </li>
                );
              return (
                <li key="edit" {...props} className="rp-action">
                  <Icon name="edit" size={14} />
                  <span>
                    {it.text
                      ? t("Create and edit…")
                      : t("Create a new {model}…", { model: inSentence(targetTitle) })}
                  </span>
                </li>
              );
            })}
            {count > options.length && (
              <li className="rp-empty" role="presentation">
                {t("{shown} of {count}. Type to find the others.", {
                  shown: fmt.integer(options.length),
                  count: fmt.integer(count),
                })}
              </li>
            )}
          </ul>
          {scoped.scope.length > 0 && (
            <div className="rp-foot">
              <span>
                {showAll
                  ? t("Showing every {model}", { model: inSentence(targetTitle) })
                  : t("Only those of the same {fields}", { fields: scopeNames })}
              </span>
              <button
                type="button"
                className="linkbtn"
                tabIndex={-1}
                onMouseDown={(e) => {
                  e.preventDefault();
                  setShowAll((s) => !s);
                }}
              >
                {showAll ? t("Narrow") : t("Show all")}
              </button>
            </div>
          )}
        </div>
      )}
      {stacked && (
        <Dialog
          bare
          size="md"
          className="rp-stack"
          title={t("New {model}", { model: inSentence(targetTitle) })}
          onClose={dropStacked}
        >
          <Suspense fallback={<p className="hint">{t("Loading…")}</p>}>
            <StartQuery.Provider value={stackedQuery}>
              <FollowsValue.Provider value={false}>
                <RecordPanel
                  key={savedRow ? saved : "new"}
                  model={target}
                  fields={visibleFields(target.fields)}
                  row={savedRow ?? null}
                  defaults={stacked}
                  withheld={[]}
                  title={targetTitle}
                  startError={saved ? undefined : refusedWith}
                  onKept={(id) => {
                    pick(id);
                    setSaved(id);
                  }}
                  onClose={dropStacked}
                  onSaved={(id) => {
                    setStacked(null);
                    pick(id);
                  }}
                />
              </FollowsValue.Provider>
            </StartQuery.Provider>
          </Suspense>
        </Dialog>
      )}
    </div>
  );
}
