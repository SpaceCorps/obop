// The record panel: the state of one record's form and the commands it runs. What it draws is in
// RecordHeader.tsx (title, summary, status, actions), RelatedChips.tsx and FormBody.tsx (F2 of the
// UI plan); what an app adds to it is registered in extensions.ts. Lane L5 (plan 2.6): the header
// from presentation.ts, actions that save first and ask what they need, sections, the full page,
// the pager and the trail, locks and read-only values.
import { useEffect, useId, useMemo, useRef, useState } from "react";
import { flushSync } from "react-dom";
import { fmt, getCurrency, inSentence, t, useFocusTrap, useI18n } from "@obop/ui";
import { planGet } from "./approvals/planApi.ts";
import { notifySent } from "./approvals/sent.ts";
import { search, type Command, type FieldMeta, type ModelMeta, type Row } from "./api.ts";
import { ActionDialog } from "./ActionDialog.tsx";
import { useData } from "./data.tsx";
import {
  amountAs,
  fromEdit,
  relocaleNumber,
  sameAsStored,
  toEdit,
  validate,
  type Edit,
} from "./edit.ts";
import { recordExtensionOf, withoutOverridden } from "./extensions.ts";
import { FormBody, flushLines, linesDirty, newLinesRegistry } from "./FormBody.tsx";
import { focusQuietly, isCovered, notChosen } from "./inputs/form.ts";
import { isMasked, isState, optionLabel, rowCurrency } from "./format.ts";
import { actionDone, actionTitle, fieldTitle } from "./labels.ts";
import { extendTrail, trailStore } from "./lastRecord.ts";
import { serverMessage } from "./serverMessage.ts";
import { DeleteDialog } from "./DeleteDialog.tsx";
import {
  matches,
  PHONE_QUERY,
  SHEET_QUERY,
  TOUCH_QUERY,
  useMedia,
  useScrollLock,
} from "./media.ts";
import {
  childrenOf,
  indexModels,
  currencyOf,
  newDefaults,
  nextActions,
  subtitleOf,
  titleOf,
  type NextActions,
  type PresentCtx,
} from "./presentation.ts";
import {
  actionLabelFor,
  avatarField,
  copyValues,
  createdRefs,
  deleteBlocked,
  keepShown,
  keyFigures,
  lockOf,
  sectionsOf,
  serverSet,
} from "./recordLayout.ts";
import { copiedLines, copiedRows, type CopySource } from "./linesCopy.ts";
import { readonlyByState } from "./readonlyWhen.ts";
import { RecordHeader } from "./RecordHeader.tsx";
import { RelatedChips } from "./RelatedChips.tsx";
import { nav, useRoute } from "./route.ts";
import "./registrations.ts";
import {
  canMove,
  initialOption,
  isGoverned,
  moveRecord,
  namedQuestionOf,
  questionOf,
} from "./workflow.ts";

type Props = {
  model: ModelMeta;
  fields: FieldMeta[];
  row: Row | null;
  /** The values a new record starts with (the page's context); presentation's defaults fill the rest. */
  defaults: Record<string, unknown>;
  withheld: string[];
  title: string;
  onClose: () => void;
  onSaved: (id: string) => void;
  /** Why the server refused what this new form was made from; the form says it from the start. */
  startError?: string;
  /** Called instead of `onSaved` when the save came from "Add a line": the panel is to stay. */
  onKept?: (id: string) => void;
  /**
   * Called when the new record `id` was made. This form goes on as that record's, so it is to stay,
   * with its key. Without it `onSaved` comes, and this form goes on only while something in it could
   * not be saved or is still open over it; `nav.made` tells until then. `here`: this form is still
   * there. Another one may have taken its place before the answer came, and must not be lost.
   */
  onMade?: (id: string, here: boolean) => void;
  /** The ids of the list the record was opened from, in its order, for the pager. */
  siblings?: readonly string[];
  /** Open another record of the same model (the pager). */
  onOpen?: (id: string) => void;
  /** Where the list's loaded page stands in the whole of it, and how to open a record by place. */
  position?: { offset: number; total: number; openAt: (index: number) => void };
  /** Whether the record fills the page (`&full=1`), and how to switch. */
  full?: boolean;
  onFull?: (on: boolean) => void;
  /** Open a new record with these values (Duplicate), a copy of the record `from`. */
  onDuplicate?: (values: Record<string, unknown>, from: CopySource) => void;
  /** The record this new one is a copy of: its lines are made with the copy (U195). */
  copyOf?: CopySource;
};

/** A record that was made, the draft last stored in it, and what to say of a rest that is not. */
type Made = { row: Row; stored: Record<string, Edit>; say?: () => void };

const without = <V,>(m: Record<string, V>, name: string): Record<string, V> =>
  Object.fromEntries(Object.entries(m).filter(([k]) => k !== name));

/** Whether `now` holds a value that `then` does not. */
const differs = (now: Record<string, unknown>, then: Record<string, unknown>) =>
  Object.keys(now).some((name) => now[name] !== then[name]);

const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);

const NO_ACTIONS: NextActions = { secondary: [], danger: [] };

/** What an open panel says of itself (`nav`). */
type OpenPanel = {
  unsaved: () => boolean;
  saving: () => Promise<void> | null;
  save: () => Promise<boolean>;
  made: NonNullable<typeof nav.made>;
};

/**
 * The open panels, the last opened last: a record created from a picker ("Create and edit…")
 * opens a second panel over the first, and only the top one answers a key pressed outside both.
 */
const openPanels: OpenPanel[] = [];

/** What `nav` says is said of the panels that are open now, in whatever order they come and go. */
function tellNav() {
  const top = openPanels.at(-1);
  nav.dirty = top ? () => openPanels.some((p) => p.unsaved()) : null;
  nav.saving = top ? () => openPanels.map((p) => p.saving()).findLast(Boolean) ?? null : null;
  // Leaving may save first (U106). Not with a panel below: a picker's dialog is over it, and the
  // record made there would still have to be picked and saved with that one.
  nav.save = top && openPanels.length === 1 ? top.save : null;
  nav.made = top?.made ?? null;
}

/** A control that owns the arrow keys (a select opens on Alt+Down, a text moves its caret). */
const OWNS_KEYS = "input, select, textarea, [contenteditable], [role=combobox], [role=listbox]";

/** What keeps an empty group of fields open: the focus, a file on its way, or one that failed. */
const IN_USE = ":focus, [role=progressbar], [role=alert]";

/**
 * A record link whose record is gone or hidden from the person says so and drops the id, instead
 * of showing the list without a word (B17). `found` is what `useRecord` answered: null when the
 * server did not return the record.
 */
export function useMissingRecord(found: Row | null | undefined, id: string, close: () => void) {
  const d = useData();
  const closeRef = useRef(close);
  closeRef.current = close;
  useEffect(() => {
    if (!id || id === "new" || found !== null) return;
    d.notify(t("This record no longer exists, or you may not see it"), "error");
    closeRef.current();
  }, [found, id]);
}

/** The record opens in a floating side panel, or as a page (docs/spec/ux.md 4.1). */
export function RecordPanel({
  model,
  fields,
  row: read,
  defaults: given,
  withheld,
  title: modelName,
  onClose,
  onSaved,
  onKept,
  onMade,
  startError,
  siblings,
  onOpen,
  position,
  full = false,
  onFull,
  onDuplicate,
  copyOf,
}: Props) {
  const data = useData();
  // Every toast of this form is about it, so a newer one replaces its refusals: a refused Create
  // does not stay beside the "created" that followed it (U158).
  const about = useId();
  const d: typeof data = {
    ...data,
    notify: (text, tone, opts) => data.notify(text, tone, { ...opts, about }),
  };
  // What the server stored with the last save stands in until the record is read again: what is
  // typed is compared with it, and an older row would make a box put back to it look unchanged.
  const [landed, setLanded] = useState<{ row: Row; over: Row | null } | null>(null);
  const row = landed && landed.over === read ? landed.row : read;
  const creating = row === null;
  const [draft, setDraft] = useState<Record<string, Edit>>({});
  // A number typed before a change of language or region is written again with the new
  // separators, so Save reads what was typed and not another number (D11).
  const { locale } = useI18n();
  const marks = useRef(fmt.separators());
  useEffect(() => {
    const now = fmt.separators();
    const was = marks.current;
    marks.current = now;
    if (was.decimal === now.decimal && was.group === now.group) return;
    setDraft((x) => {
      const out = { ...x };
      for (const f of fields)
        if ((f.kind === "decimal" || f.kind === "money") && typeof out[f.name] === "string")
          out[f.name] = relocaleNumber(out[f.name] as string, was, now);
      return out;
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [locale]);
  // What went wrong is kept as names and as the server's own words, and the sentence is written
  // when it is drawn: text kept finished would stay in the language it was written in after a
  // change of language (the panel keeps its state through one).
  const [invalid, setInvalid] = useState<Record<string, true>>({}); // failed the check at Save
  const [refused, setRefused] = useState<Record<string, string>>({}); // the server's words, by field
  // The record that already has a value refused as taken, by field (U135).
  const [clash, setClash] = useState<Record<string, { href: string; label: string }>>({});
  const [error, setError] = useState<{ raw: string } | null>(null); // the server's words, for the form
  // Text typed into a picker that picks no record yet: the save waits for a choice (U194).
  const [held, setHeld] = useState<Record<string, string>>({});
  // Refused saves that marked a field, counted so that the form goes to it each time (U150).
  const [attempt, setAttempt] = useState(0);
  const hold = (name: string, text: string | null) =>
    setHeld((m) =>
      text === null
        ? name in m
          ? without(m, name)
          : m
        : m[name] === text
          ? m
          : { ...m, [name]: text },
    );
  const clearField = (name: string) => {
    setInvalid((m) => without(m, name));
    setRefused((m) => without(m, name));
  };
  const [busy, setBusy] = useState(false);
  const [deleting, setDeleting] = useState(false);
  // An action waiting for its question to be answered (ActionDialog), and why the server refused
  // it: the question stays open until the server answers and says why it did not run (U058).
  const [asking, setAsking] = useState<Command | null>(null);
  const [refusal, setRefusal] = useState<string | null>(null);
  const askingRef = useRef(asking);
  askingRef.current = asking;
  // What the last action made, to open it ("Draft invoice created · Open").
  const [made, setMade] = useState<{ field: FieldMeta; id: string }[]>([]);
  const panel = useRef<HTMLElement>(null);
  // Up to 1024 px the record is a sheet over the list, full-screen on a phone (D2).
  const sheet = useMedia(SHEET_QUERY);
  const phone = useMedia(PHONE_QUERY);
  useFocusTrap(panel, sheet);
  useScrollLock(sheet);
  const statusField = fields.find(isState);
  const canEdit = creating ? model.can_create : model.can_update;
  // What the model's registrations add (extensions.ts): the Sign app's signing links.
  const ext = recordExtensionOf(model.name);
  // The word for this one record in the panel's sentences.
  const title = ext.noun?.(row) ?? modelName;
  const moduleId = d.models.get(model.name)?.module.id ?? "";
  const index = useMemo(() => indexModels(d.modules), [d.modules]);
  const ctx: PresentCtx = {
    refText: d.refText,
    rowOf: (m, id) => d.store.cached(m)?.find((r) => r.id === id),
    modelOf: (m) => index.get(m),
    moduleId,
    instanceCurrency: getCurrency(),
  };

  // A new record starts with the page's values over the presentation's defaults (today for a
  // required date, the instance's currency, the hints of the package).
  const defaults = useMemo(
    () =>
      creating
        ? newDefaults({ ...model, fields }, { instanceCurrency: getCurrency(), route: given })
        : given,
    // The panel is keyed by the record and its defaults: they are read once.
    [],
  );

  // A governed field (D48) starts at its first option and then moves only through actions.
  const governed = (f: FieldMeta) => isGoverned(model, f);
  // A record's money is in its own currency, else the one its journal or company is in
  // (`ui.currency_from`). The stored integers are in the currency of the stored record; the boxes
  // are in the currency the form holds now, so a currency or a journal chosen and not saved yet
  // decides how an amount is read.
  const stored: Record<string, unknown> = row ?? defaults;
  const currencyIn = (record: Record<string, unknown>) =>
    rowCurrency(record) ??
    currencyOf({ id: row?.id ?? "", ...record } as Row, model, {
      ...ctx,
      rowOf: (m, id) => d.store.peek(m)?.find((r) => r.id === id),
    });
  const storedCurrency = currencyIn(stored);
  const currency = currencyIn({ ...stored, ...draft });
  const baseline = (f: FieldMeta): Edit =>
    creating && governed(f) ? initialOption(f) : toEdit(f, stored[f.name], storedCurrency);
  const value = (f: FieldMeta): Edit =>
    f.name in draft
      ? draft[f.name]!
      : f.kind === "money"
        ? amountAs(f, stored[f.name], storedCurrency, currency)
        : baseline(f);
  const masked = (f: FieldMeta) => !!row && isMasked(row[f.name]) && !(f.name in draft);
  // In another currency than the stored one the same text stands for another integer (50.00 kronor
  // is 5000, 50 yen is 50), so an amount is compared by what would be stored, not by its text.
  const amountMoved = (f: FieldMeta) => {
    if (f.kind !== "money" || currency === storedCurrency) return false;
    const r = fromEdit(f, value(f), currency, true);
    return "error" in r || r.value !== (stored[f.name] ?? null);
  };
  // The last request of this form that went for approval, and what it holds.
  const asked = useRef<{ plan: string; body: Record<string, unknown> } | null>(null);
  useEffect(() => {
    // Granted meanwhile: what the record holds by now is not unsaved, however it was typed.
    const was = asked.current?.body ?? {};
    for (const f of fields.filter((x) => x.name in was && same(was[x.name], row?.[x.name]))) {
      const r = fromEdit(f, value(f), currency);
      if ("value" in r && same(r.value, was[f.name])) setDraft((x) => without(x, f.name));
    }
  }, [read]);
  // An unset switch shows No: choosing No for it is a change that writes an explicit false.
  const changed = (f: FieldMeta) =>
    amountMoved(f) ||
    (f.name in draft &&
      (draft[f.name] !== baseline(f) ||
        (!!row && f.kind === "bool" && !sameAsStored(f, row[f.name], draft[f.name]!))));
  // The save that is on its way: leaving waits for it instead of asking about it (`nav.saving`).
  const saving = useRef<Promise<void> | null>(null);
  // A save and the one that follows it with what was typed meanwhile: a way out waits for both, or
  // its question would offer to discard what is sent next.
  const chain = useRef<Promise<void> | null>(null);
  const wholly = <T,>(work: Promise<T>): Promise<T> => {
    // Not for a new record: its one save ends by going to the record, which must not wait for it.
    if (creating) return work;
    const all = Promise.allSettled([chain.current, work]).then(() => {
      if (chain.current === all) chain.current = null;
    });
    chain.current = all;
    return work;
  };
  // While it is, a box put back as it was differs from what is about to be stored.
  const dirty = fields.some(changed) || Object.keys(held).length > 0 || !!saving.current;
  // Unsaved line edits count as unsaved changes: leaving asks first, and Save saves them too.
  const lines = useRef(newLinesRegistry()).current;
  const dirtyRef = useRef(dirty);
  dirtyRef.current = dirty;
  // A deleted record has nothing left to save: closing it asks nothing.
  const gone = useRef(false);
  // The record this form has made and goes on with, where nobody took it (`onMade`).
  const unfinished = useRef("");
  // What only waits for approval is not lost by leaving: the request holds it.
  const unsaved = () =>
    !gone.current && ((dirtyRef.current && !latest.current.waits()) || linesDirty(lines));
  const saveAll = useRef<() => Promise<boolean>>(async () => false);

  // A frozen record (meta `guard`) keeps only its mutable fields; the server says the same. A field
  // whose `ui.readonly_when` holds on the saved record is shown read-only too (R6).
  const lock = lockOf(model, row);
  const fixed = (f: FieldMeta) =>
    !canEdit || serverSet(f) || (!!lock && !lock.mutable.has(f.name)) || readonlyByState(f, row);
  const writable = (f: FieldMeta) => !fixed(f) && !masked(f);
  // Typed in a field that was locked since (by the save itself, say): it cannot be saved, and its
  // box goes on showing it until the person discards it.
  const stuck = (f: FieldMeta) => fixed(f) && (f.name in held || (f.name in draft && changed(f)));
  const editable = fields.some((f) => stuck(f) || (!fixed(f) && !governed(f) && f !== statusField));

  const label = row ? titleOf(model, row, ctx) : "";
  const figures = keyFigures(model, fields, row);
  const shownInHeader = new Set(figures.filter((f) => f.computed).map((f) => f.name));
  // `ui.hidden` keeps a field out of the form too (docs/MODULES.md).
  // A number that is the title is not said again as a field (U216).
  const isTitle = (f: FieldMeta) => !!f.sequence && !!row && String(row[f.name] ?? "") === label;
  const bodyFields = fields.filter(
    (f) =>
      f !== statusField &&
      !f.ui?.hidden &&
      !(creating && serverSet(f)) &&
      !shownInHeader.has(f.name) &&
      !isTitle(f),
  );
  const shownSections = useRef(new Set<string>()).current;
  // The field the address names (`&field=`, Q19): also a later link to another field of the
  // record that is already open.
  const [route] = useRoute();
  const focusField =
    row && route.id === row.id && fields.some((f) => f.name === route.field)
      ? route.field
      : undefined;
  const sections = keepShown(
    sectionsOf(model, bodyFields, {
      creating,
      row,
      state: statusField ? String(value(statusField)) : undefined,
      lines: childrenOf(model, index).length > 0,
      filled: (f) => {
        const v = value(f);
        return v !== "" && v !== false;
      },
    }),
    shownSections,
  );
  const chips = row ? subtitleOf(model, row, ctx).split(" · ").filter(Boolean).slice(0, 3) : [];
  const actions = row ? withoutOverridden(nextActions(model, row), ext.overrides) : NO_ACTIONS;
  const mayDelete = !!row && model.can_delete && !deleteBlocked(model, row);

  // The trail of records: a link followed inside this panel makes the next panel a step deeper.
  const key = row ? `${model.name}:${row.id}` : "";
  const [crumbs, setCrumbs] = useState(trailStore.trail);
  useEffect(() => {
    if (!row) return;
    const href = d.linkTo(model.name, { id: row.id }) ?? "";
    trailStore.trail = extendTrail(trailStore.trail, { key, label, href }, trailStore.from);
    trailStore.from = null;
    setCrumbs(trailStore.trail);
    // The label is read again when it changes (a number assigned); the trail is made once.
  }, [key]);
  useEffect(() => {
    if (!row || !label) return;
    trailStore.trail = trailStore.trail.map((c) => (c.key === key ? { ...c, label } : c));
    setCrumbs(trailStore.trail);
  }, [label]);
  const shownCrumbs = crumbs.length > 1 && crumbs[crumbs.length - 1]?.key === key ? crumbs : [];

  // The pager: the neighbours in the list's order, across the list's pages.
  const at = row && siblings ? siblings.indexOf(row.id) : -1;
  const offset = position?.offset ?? 0;
  const total = position?.total ?? siblings?.length ?? 0;
  const openAt = (index: number) => {
    const here = siblings?.[index - offset];
    if (here) onOpen?.(here);
    else position?.openAt(index);
  };
  const place = offset + at;
  const pager =
    at >= 0 && total > 1 && onOpen
      ? {
          index: place,
          total,
          prev: place > 0 ? () => openAt(place - 1) : undefined,
          next: place < total - 1 ? () => openAt(place + 1) : undefined,
        }
      : undefined;
  const pagerRef = useRef(pager);
  pagerRef.current = pager;

  const me = useRef<OpenPanel>({
    unsaved,
    saving: () => chain.current ?? saving.current,
    save: () => saveAll.current(),
    made: () => ({
      id: gone.current ? "" : unfinished.current,
      unsaved: unsaved(),
      saving: !!(chain.current ?? saving.current),
      gone: gone.current,
    }),
  }).current;
  // Leaving with unsaved edits asks first (hash navigation, tab close). The place among the open
  // panels is the moment this one opened, whatever is drawn again later.
  useEffect(() => {
    openPanels.push(me);
    tellNav();
    const before = (e: BeforeUnloadEvent) => {
      if (unsaved()) e.preventDefault();
    };
    addEventListener("beforeunload", before);
    return () => {
      openPanels.splice(openPanels.indexOf(me), 1);
      tellNav();
      removeEventListener("beforeunload", before);
    };
  }, []);

  // Focus while open: a new record's first field, so that typing goes into it (not on a touch
  // screen, where the keyboard would jump up), else the panel. Give focus back where it was.
  useEffect(() => {
    const opener = document.activeElement as HTMLElement | null;
    const first =
      creating && !matches(TOUCH_QUERY)
        ? panel.current?.querySelector<HTMLElement>(
            ".fields input:not([type=hidden]):not([type=file]):not([readonly]):not(:disabled), " +
              ".fields select:not(:disabled), .fields textarea:not([readonly]):not(:disabled)",
          )
        : null;
    if (first) focusQuietly(first);
    else panel.current?.focus({ preventScroll: true });
    return () => {
      if (opener && document.contains(opener)) opener.focus({ preventScroll: true });
    };
  }, []);

  // The form as it was last drawn, for what goes on after a save was answered. `sendable`: a save
  // has something to send, and not only what was typed in a field that is locked by now.
  const locked = fields.filter(stuck).map((f) => f.name);
  const sendable = !creating && fields.some((f) => writable(f) && (changed(f) || f.name in held));
  /** What a save sends of the form as it is. */
  const toSend = () => {
    const body: Record<string, unknown> = {};
    for (const f of fields.filter(writable)) {
      const r = fromEdit(f, value(f), currency);
      const v = "error" in r ? value(f) : r.value;
      if (creating) {
        if (governed(f)) continue; // the server starts it at the first option
        if (v !== null && (f.kind !== "bool" || v === true || f.name in draft)) body[f.name] = v;
      } else if (changed(f)) body[f.name] = v;
    }
    return body;
  };
  const sentAway = (plan: string, body: Record<string, unknown>) => {
    asked.current = { plan, body };
    notifySent(d.notify, plan);
  };
  /** The last request, when it is for `body`; what it holds besides is stored by now. */
  const askedFor = (body: Record<string, unknown>) => {
    const was = asked.current;
    const now: Record<string, unknown> = { ...row, ...body };
    const names = Object.keys({ ...was?.body, ...body });
    return was && names.every((name) => same(was.body[name], now[name])) ? was : null;
  };
  /** Whether all that is not saved waits for approval. */
  const waits = () => !locked.length && !Object.keys(held).length && !!askedFor(toSend());
  const now = { save, read, draft, held, value, changed, currency, sendable, locked, waits };
  const latest = useRef(now);
  latest.current = now;
  /** What the last save that was sent held, and the record's id once the server stored it. */
  const last = useRef({ draft, held, id: null as string | null });
  /** Something is not in the last save. `dirtyRef` cannot say it for a form that is gone: it is
   * never drawn again, so that stays true whatever was stored. */
  const typedSince = () =>
    differs(latest.current.draft, last.current.draft) ||
    differs(latest.current.held, last.current.held);
  /** Save, and once more what was typed meanwhile. What is typed after that stays, not saved:
   * saving until nothing is left has no end while somebody types on. */
  const saveBoth = async () => {
    if (!dirtyRef.current) return true;
    // Only what was typed in a locked field is left: that stays, and keeps no action from running.
    if (!creating && !saving.current && !latest.current.sendable) return true;
    if ((await latest.current.save()) === null) return false;
    const { sendable, save: again } = latest.current;
    return !(typedSince() && sendable) || (await again()) !== null;
  };
  const saveTyped = () => wholly(saveBoth());
  const saveEverything = async () => {
    if (linesDirty(lines) && !(await flushLines(lines))) return false;
    if (!(await saveBoth())) return !unsaved();
    // A picker's dialog that was opened meanwhile may hold something too.
    if (
      !openPanels.some((p) => p !== me && p.unsaved()) &&
      (!dirtyRef.current || !(typedSince() || latest.current.locked.length))
    )
      return true;
    d.notify(t("You have unsaved changes. Save or discard them first."), "info");
    return false;
  };
  saveAll.current = () => wholly(saveEverything());
  useEffect(() => {
    const on = (e: KeyboardEvent) => {
      if (e.defaultPrevented) return;
      // A key pressed in this panel is this panel's; one pressed elsewhere only the top panel's.
      const target = e.target instanceof Node ? e.target : null;
      const inside = !!target && !!panel.current?.contains(target);
      if (!inside && openPanels.at(-1) !== me) return;
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "s") {
        e.preventDefault();
        if (linesDirty(lines)) void flushLines(lines);
        if (dirtyRef.current || creating) void latest.current.save();
      } else if (e.altKey && (e.key === "ArrowUp" || e.key === "ArrowDown")) {
        // A select, a text or a picker keeps its own arrow keys (images reorder with them too).
        if (target instanceof Element && target.closest(OWNS_KEYS)) return;
        const go = e.key === "ArrowUp" ? pagerRef.current?.prev : pagerRef.current?.next;
        if (go) {
          e.preventDefault();
          go();
        }
      } else if (e.key === "Escape" && !document.querySelector(".overlay")) {
        onClose();
      }
    };
    addEventListener("keydown", on);
    return () => removeEventListener("keydown", on);
  }, [onClose, creating]);

  function failure(message: string, sent?: Record<string, unknown>) {
    d.notify(serverMessage(message), "error");
    showRefusal(message, sent);
  }
  /** Mark the fields that failed the check. One is named in the toast, as it may be out of sight. */
  function markWrong(errs: Record<string, string>) {
    const wrong = Object.values(errs);
    setInvalid(Object.fromEntries(Object.keys(errs).map((name) => [name, true as const])));
    d.notify(wrong.length === 1 ? wrong[0]! : t("Fix the highlighted fields first"), "error", {
      untilOk: true,
    });
    setAttempt((n) => n + 1);
  }
  // What refused the one-click create that opened this form (U087), said in the form.
  useEffect(() => {
    if (startError) showRefusal(startError);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  /** A refusal of the server's: at the field it names, else above the form. */
  function showRefusal(message: string, sent: Record<string, unknown> = defaults) {
    const prefix = `${model.name}.`;
    // A field that is not drawn cannot carry the words: the banner says them.
    const f = message.startsWith(prefix)
      ? fields.find((x) => !x.ui?.hidden && message.startsWith(`${prefix}${x.name} `))
      : undefined;
    // The server's English is matched first, then shown in the person's language (when drawn).
    if (f) {
      setRefused((e) => ({ ...e, [f.name]: message }));
      setAttempt((n) => n + 1);
      void findClash(f, message, sent);
    } else {
      setError({ raw: message });
      // The error banner is at the top of the panel; scroll there so the person sees it.
      panel.current?.scrollTo?.({ top: 0, behavior: "smooth" });
    }
  }

  /** The record that already has a value refused as taken, found as the person may find it. */
  async function findClash(f: FieldMeta, message: string, sent: Record<string, unknown>) {
    if (!/ must be unique: (?!that value )/.test(message)) return;
    const scope = / with the same ([\w ]+)$/.exec(message)?.[1]?.split(" and ") ?? [];
    const filter = [f.name, ...scope].map((field) => ({
      field,
      op: "eq" as const,
      value: sent[field] ?? row?.[field],
    }));
    if (filter.some((c) => c.value === undefined || c.value === null)) return;
    const found = await search(d.token, model.name, { filter, limit: 2 });
    const other = "error" in found ? undefined : found.rows.find((r) => r.id !== row?.id);
    const href = other && d.linkTo(model.name, { id: other.id });
    if (other && href)
      setClash((c) => ({ ...c, [f.name]: { href, label: d.recordLabel(model.name, other) } }));
  }

  /**
   * Save or create; the id of the saved record, or null when nothing was saved. `more`: a line is
   * added next, so a panel that closes on a save (a picker's dialog) stays open (`onKept`). It is
   * called before the record's own form is there, which then opens the line.
   */
  async function save(more?: (id: string) => void): Promise<string | null> {
    // A second Ctrl+S or Create while a new record is on its way makes no second record.
    if (creating && (saving.current || last.current.id !== null)) return null;
    if (row && saving.current) {
      // One save at a time, so that nothing older is stored last. This one goes when the other is
      // answered, with the form as it is then, if that has something the other did not send.
      const next = async () => {
        while (saving.current) await saving.current;
        const { sendable, save: again } = latest.current;
        return typedSince() && sendable ? again(more) : last.current.id;
      };
      return wholly(next());
    }
    setError(null);
    const editable = fields.filter(writable);
    const errs = validate(
      editable,
      value,
      creating ? undefined : (f) => changed(f) || f.required,
      currency,
      // A value left as stored is not held to limits lowered since it was written (D90).
      (f) => !creating && !changed(f),
    );
    for (const f of editable)
      if (held[f.name] !== undefined) errs[f.name] = notChosen(held[f.name]!);
    setInvalid({});
    setRefused({});
    setClash({});
    if (Object.keys(errs).length) {
      markWrong(errs);
      return null;
    }
    if (locked.length && !sendable) {
      d.notify(t("Your changes are not saved yet."), "error");
      return null;
    }
    const body = toSend();
    // The same was sent for approval before. It is not sent again, unless it was decided against.
    const before = askedFor(body);
    // A change the app wants a yes for (an extension's `confirmSave`) is asked first; Keep editing
    // saves nothing and leaves the form as it is.
    if (row && !creating && !before) {
      for (const ask of ext.confirmSave) {
        const question = ask(row, body);
        if (question && nav.ask && !(await nav.ask(question, t("Save"), t("Keep editing"))))
          return null;
      }
    }
    setBusy(true);
    // Until the server has answered, a way out (Escape, a link, Back) waits; it goes on when this
    // function is over, so after `onSaved` has put the saved record in the address.
    let over = () => {};
    const sent = new Promise<void>((done) => (over = done));
    const answered = () => {
      if (saving.current === sent) saving.current = null;
    };
    saving.current = sent;
    last.current = { draft, held, id: null };
    try {
      const plan = before && (await planGet(d.token, before.plan));
      const state = plan && (plan.ok ? plan.value.status : "waiting");
      if (state === "approved") {
        if (!creating) asked.current = null;
        void d.changed(model.name);
      }
      const r =
        state === "approved" && !creating
          ? { kind: "ok" as const, value: {} }
          : before && (state === "waiting" || state === "approved")
            ? { kind: "approval" as const, planId: before.plan }
            : creating
              ? await d.run(`${model.name}.create`, body)
              : await d.run(`${model.name}.update`, { id: row.id, ...body });
      let id: string | null = null;
      let fresh: Made | null = null;
      if (r.kind === "ok") {
        d.notify(creating ? t("{model} created", { model: title }) : t("Saved"));
        id = last.current.id = String((r.value as Row).id ?? row?.id);
        if (creating) {
          // The lines of a copy are part of saving it: Create stays off and a way out waits until
          // they are made (U195).
          if (copyOf) await copyLines(copyOf, id);
          fresh = await saveLate({ ...body, ...(r.value as Row), id }, body);
        }
      }
      answered();
      const covered = isCovered(panel.current);
      // A picker's dialog is done with its record, unless something in it still needs this form.
      const stays =
        !!fresh &&
        (!!onMade ||
          !!fresh.say ||
          covered ||
          !!panel.current?.querySelector("input[aria-busy=true]"));
      const all = id !== null && !fresh?.say;
      // Before the record's form is there, which opens the line; none opens under a dialog.
      if (all && !covered) more?.(id!);
      // Its empty groups fold now, as those of any record, but for one that is in use.
      if (creating && all && !covered)
        for (const key of shownSections)
          if (!panel.current?.querySelector(`[data-group="${key}"] :is(${IN_USE})`))
            shownSections.delete(key);
      // Drawn at once: who waited for this save (a way out, the next save) finds what is unsaved
      // now. What was sent leaves the draft, and what was typed since stays in it.
      flushSync(() => {
        setBusy(false);
        if (r.kind !== "ok") return;
        if (creating && !stays) {
          setDraft({});
          return setHeld({});
        }
        const over = latest.current.read;
        const stored = fresh?.stored ?? draft;
        setLanded({ row: fresh?.row ?? { ...over, ...body, ...(r.value as Row) }, over });
        setDraft((x) =>
          Object.fromEntries(
            Object.entries(x).filter(([name, v]) => stored[name] !== v || locked.includes(name)),
          ),
        );
      });
      if (fresh && stays) {
        fresh.say?.();
        // Nobody is taken out of the box they type in. The button that was pressed is off now.
        if (panel.current?.querySelector(".fgrid :focus")) setAttempt(attempt);
        else if (all && !covered) {
          panel.current?.focus({ preventScroll: true });
          panel.current?.scrollTo?.({ top: 0 });
        }
        if (onMade) onMade(fresh.row.id, !!panel.current);
        else unfinished.current = fresh.row.id;
        return all ? id : null;
      }
      if (id !== null) {
        if (more && onKept) onKept(id);
        else onSaved(id);
      } else if (r.kind === "approval") {
        if (r.planId !== before?.plan) sentAway(r.planId, body);
        else if (state === "approved") d.notify(t("Approved"));
        else d.notify(t("{label}, waiting for approval", { label: label || title }), "info");
      } else if (r.kind === "error") failure(r.message, body);
      return id;
    } finally {
      answered();
      over();
    }
  }

  /**
   * What was typed while the new record `row` was being made (with `sent`) is saved in it, all of it
   * at once as any save does. What could not be saved stays in this form.
   */
  async function saveLate(row: Row, sent: Record<string, unknown>): Promise<Made> {
    let stored = draft;
    // A round takes what was typed during the one before: five, and somebody who types on is told.
    for (let round = 1; ; round++) {
      const now = latest.current;
      last.current = { draft: now.draft, held: now.held, id: row.id };
      const left = (say: () => void): Made => ({ row, stored, say });
      const errs: Record<string, string> = {};
      for (const [name, text] of Object.entries(now.held)) errs[name] = notChosen(text);
      const body: Record<string, unknown> = {};
      for (const f of fields) {
        // After Discard a box is empty and not in the draft: that empties nothing in the record.
        if (!writable(f) || governed(f) || !(f.name in now.draft || now.changed(f))) continue;
        const r = fromEdit(f, now.value(f), now.currency);
        const was = sent[f.name] ?? (f.kind === "bool" ? false : null);
        if ("error" in r) errs[f.name] ??= r.error;
        else if (JSON.stringify(r.value) !== JSON.stringify(was)) body[f.name] = r.value;
      }
      if (Object.keys(errs).length) return left(() => markWrong(errs));
      if (!Object.keys(body).length) return { row, stored: now.draft };
      if (round > 5) return left(() => d.notify(t("Your changes are not saved yet."), "error"));
      const r = await d.run(`${model.name}.update`, { id: row.id, ...body });
      if (r.kind === "approval") return left(() => sentAway(r.planId, body));
      if (r.kind === "error") return left(() => failure(r.message, body));
      stored = now.draft;
      sent = { ...sent, ...body };
      row = { ...row, ...body, ...(r.value as Row) };
    }
  }

  /** Make the original's lines on the copy `id`, one bulk create for each kind of line. */
  async function copyLines(from: CopySource, id: string) {
    // Amounts are not copied into a record of another currency (D122).
    const into = currency ?? getCurrency();
    const was = from.currency ?? getCurrency();
    const notCopied = (reason: string) =>
      d.notify(
        t("The lines of {name} were not copied: {reason}", { name: from.label, reason }),
        "error",
      );
    for (const { child, via } of copiedLines(model, index)) {
      const priced = child.fields.some((f) => f.kind === "money");
      if (priced && into !== was)
        return d.notify(
          t(
            "The lines of {name} are priced in {from}, so they were not copied to a record in {to}.",
            {
              name: from.label,
              from: was,
              to: into,
            },
          ),
          "error",
        );
      const read = await copiedRows(d.token, child, via, from.id, id);
      if ("error" in read) return notCopied(serverMessage(read.error));
      if (!read.rows.length) continue;
      const made = await d.run(`${child.name}.bulk_create`, {
        rows: read.rows,
        mode: "all_or_nothing",
      });
      if (made.kind === "approval") notifySent(d.notify, made.planId);
      else if (made.kind === "error") notCopied(serverMessage(made.message));
    }
    // The record's totals are computed from its lines: read it again.
    void d.changed(model.name);
  }

  /**
   * A move by "Move to…" or the status bar that an action makes asks what the action button asks
   * (its words, its confirm, a danger): the same move never runs unasked by another way (#104).
   * True when the question is now open.
   */
  function askedFirst(f: FieldMeta, to: string): boolean {
    if (!row) return false;
    const m = canMove(model, f, row[f.name] as string | undefined, to, title, row);
    if (!m.action || !m.allowed || !asks(m.action)) return false;
    setAsking(m.action);
    return true;
  }

  async function setStatus(s: string) {
    if (!statusField || creating || busy) return;
    if (!governed(statusField) && !model.can_update) return;
    if (askedFirst(statusField, s)) return;
    setBusy(true);
    setError(null);
    const out = await moveRecord(d.run, model, statusField, row, s, title);
    setBusy(false);
    if (out.kind === "ok") {
      setDraft((x) => without(x, statusField.name));
      d.notify(
        t("{field}: {values}", {
          field: fieldTitle(statusField),
          values: optionLabel(s, statusField),
        }),
      );
    } else if (out.kind === "approval") notifySent(d.notify, out.planId);
    else {
      // The server's own words (D48), also inline so they stay readable.
      setError({ raw: out.raw });
      d.notify(out.message, "error");
    }
  }

  const needsOf = (a: Command): FieldMeta[] =>
    (a.ui?.needs ?? [])
      .map((n) => model.fields.find((f) => f.name === n))
      .filter((f): f is FieldMeta => !!f);

  /** An action button was pressed: ask first when it needs words or a confirm, else run it. */
  const asks = (a: Command) =>
    needsOf(a).length > 0 || !!questionOf(model, a) || actions.danger.some((x) => x.id === a.id);
  function requestAction(a: Command) {
    if (!row || busy) return;
    if (asks(a)) setAsking(a);
    else void runAction(a, {});
  }

  /** Run an action; unsaved input is saved first, so nothing typed is lost (B4). */
  async function runAction(a: Command, extra: Record<string, unknown>) {
    if (!row) return;
    setRefusal(null);
    if (!(await saveTyped())) return setAsking(null);
    setBusy(true);
    setError(null);
    setMade([]);
    const r = await d.run(a.id, { id: row.id, ...extra });
    setBusy(false);
    const name = actionTitle(a);
    const refusedBy = (raw: string) => {
      const reason = serverMessage(raw);
      d.notify(
        a.needs_approval ? t("{name} was refused: {reason}", { name, reason }) : reason,
        "error",
      );
    };
    // Refused while its question is still open: the question says why, with what was typed in it.
    if (r.kind === "error" && askingRef.current === a) {
      setRefusal(r.message);
      return refusedBy(r.message);
    }
    setAsking(null);
    if (r.kind === "ok") {
      const after = (r.value ?? {}) as Record<string, unknown>;
      const f = a.field ? model.fields.find((x) => x.name === a.field) : undefined;
      const now = { ...row, ...after } as Row;
      d.notify(
        actionDone(a) ??
          (f && a.to
            ? t("{model} {name} is now {state}", {
                model: title,
                name: titleOf(model, now, ctx),
                state: inSentence(optionLabel(a.to, f)),
              })
            : t("{name} done", { name })),
      );
      setMade(createdRefs(model, row, after).map((x) => ({ field: x, id: String(after[x.name]) })));
    } else if (r.kind === "approval") notifySent(d.notify, r.planId);
    else {
      setError({ raw: r.message });
      refusedBy(r.message);
    }
  }

  async function moveField(f: FieldMeta, to: string) {
    if (!row || busy) return;
    if (askedFirst(f, to)) return;
    if (!(await saveTyped())) return;
    setBusy(true);
    setError(null);
    const out = await moveRecord(d.run, model, f, row, to, title);
    setBusy(false);
    if (out.kind === "ok")
      d.notify(
        t("{field}: {values}", {
          field: fieldTitle(f),
          values: optionLabel(to, f),
        }),
      );
    else if (out.kind === "approval") notifySent(d.notify, out.planId);
    else {
      setError({ raw: out.raw });
      d.notify(out.message, "error");
    }
  }

  return (
    <>
      {sheet && <div className="record-scrim" aria-hidden="true" onClick={onClose} />}
      <aside
        className={`record panel${sheet ? " sheet" : ""}${phone ? " phone" : ""}${full ? " full" : ""}`}
        aria-label={t("{model} record", { model: title })}
        role={sheet ? "dialog" : undefined}
        aria-modal={sheet || undefined}
        ref={panel}
        tabIndex={-1}
        onClickCapture={(e) => {
          // A link to another record followed from here continues the trail.
          if (row && (e.target as HTMLElement).closest("a[href^='#/']")) trailStore.from = key;
        }}
      >
        <RecordHeader
          model={model}
          fields={fields}
          row={row}
          title={title}
          label={label}
          phone={phone}
          busy={busy}
          statusField={statusField}
          value={value}
          governed={governed}
          pickStatus={(s) => {
            if (statusField) setDraft({ ...draft, [statusField.name]: s });
          }}
          setStatus={(s) => void setStatus(s)}
          actions={actions}
          runAction={requestAction}
          saveFirst={saveTyped}
          extensions={ext}
          onDelete={mayDelete ? () => setDeleting(true) : undefined}
          onDuplicate={
            row && onDuplicate && model.can_create
              ? () => {
                  // The copy is taken from what is saved: saved on the way out, unsaved changes
                  // would be in the original and in the copy's lines but not in its fields.
                  if (dirty || linesDirty(lines))
                    return d.notify(
                      t("You have unsaved changes. Save or discard them first."),
                      "info",
                    );
                  onDuplicate(copyValues(model, fields, row, governed), {
                    id: row.id,
                    label: label || d.recordLabel(model.name, row),
                    currency: storedCurrency,
                  });
                }
              : undefined
          }
          onClose={onClose}
          between={!creating && <RelatedChips model={model} id={row.id} />}
          figures={figures}
          currency={storedCurrency}
          chips={chips}
          avatar={avatarField(fields)}
          personal={sections.find((s) => s.personal)?.label === ""}
          crumbs={shownCrumbs}
          pager={pager}
          full={full}
          onFull={onFull}
          lock={lock}
        />
        {error && (
          <p role="alert" className="error banner">
            {serverMessage(error.raw)}
          </p>
        )}
        {made.length > 0 && (
          <p className="rec-made" role="status">
            {made.map(({ field: f, id }) => {
              const href = f.to ? d.linkTo(f.to, { id }) : null;
              return (
                <span key={f.name}>
                  {t("{name} created", { name: fieldTitle(f) })}
                  {href && (
                    <>
                      {" · "}
                      <a href={href}>{t("Open")}</a>
                    </>
                  )}
                </span>
              );
            })}
          </p>
        )}
        {!creating &&
          ext.panels.map((Panel, i) => (
            <Panel key={i} model={model} fields={fields} row={row} busy={busy} value={value} />
          ))}
        <FormBody
          focusField={focusField}
          lines={lines}
          model={model}
          fields={fields}
          row={row}
          title={title}
          canEdit={canEdit}
          phone={phone}
          busy={busy}
          dirty={dirty}
          statusField={statusField}
          currency={currency}
          withheld={withheld}
          error={error}
          clash={clash}
          invalid={invalid}
          refused={refused}
          held={held}
          onHold={hold}
          attempt={attempt}
          value={value}
          masked={masked}
          changed={changed}
          governed={governed}
          sections={sections}
          copyOf={copyOf}
          fixed={(f) => fixed(f) && !stuck(f)}
          editable={editable}
          locked={!!lock}
          onEdit={(name, v) => {
            setDraft((x) => ({ ...x, [name]: v }));
            hold(name, null);
          }}
          clearField={clearField}
          onMove={(f, to) => void moveField(f, to)}
          onSubmit={() => void save()}
          onDiscard={() => {
            if (dirty) {
              flushSync(() => {
                setDraft({});
                setHeld({});
                setInvalid({});
                setRefused({});
                setError(null);
              });
              // Over a picker: that takes the record which was made, if it is still there.
              if (unfinished.current) onClose();
            } else onClose();
          }}
          save={save}
        />
        {asking && (
          <ActionDialog
            action={asking}
            label={actionLabelFor(asking, inSentence(title))}
            needs={needsOf(asking)}
            question={
              // The package's question; for a danger action without one, the one that names the
              // record (with the no-way-back sentence when it is one); else the question of a
              // step with no way back (#102).
              actions.danger.some((x) => x.id === asking.id)
                ? namedQuestionOf(model, asking, actionLabelFor(asking, inSentence(title)), label)
                : questionOf(model, asking)
            }
            danger={actions.danger.some((x) => x.id === asking.id)}
            currency={currency}
            initial={Object.fromEntries(needsOf(asking).map((f) => [f.name, value(f)]))}
            busy={busy}
            error={refusal === null ? null : serverMessage(refusal)}
            onCancel={() => {
              setAsking(null);
              setRefusal(null);
            }}
            onConfirm={(values) => void runAction(asking, values)}
          />
        )}
        {deleting && row && (
          <DeleteDialog
            model={model}
            noun={inSentence(title)}
            records={[{ id: row.id, label: label || d.recordLabel(model.name, row) }]}
            onClose={() => setDeleting(false)}
            onDone={(results) => {
              gone.current = results.every((r) => r.status === "deleted");
              onClose();
            }}
          />
        )}
      </aside>
    </>
  );
}
