import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type DragEvent,
  type KeyboardEvent,
  type TouchEvent,
} from "react";
import {
  getCurrency,
  inSentence,
  panelId,
  t,
  tabId,
  Tabs,
  useI18n,
  type MenuItem,
  type Wording,
} from "@obop/ui";
import { notifySent } from "../approvals/sent.ts";
import {
  search,
  type Command,
  type FieldMeta,
  type ModelMeta,
  type Row,
  type ServerFilter,
} from "../api.ts";
import { ActionDialog } from "../ActionDialog.tsx";
import { Cell, FieldInput } from "../fields.tsx";
import { useData } from "../data.tsx";
import { fromEdit, toEdit, type Edit } from "../edit.ts";
import { readPref, writePref } from "../favorites.ts";
import { isEmpty, isState } from "../format.ts";
import { notChosen } from "../inputs/form.ts";
import { actionDone, actionTitle, fieldTitle } from "../labels.ts";
import { MoneySums } from "./MoneySums.tsx";
import { PHONE_QUERY, useMedia } from "../media.ts";
import {
  currencyOf,
  defaultOrder,
  newDefaults,
  nextActions,
  titleFieldsOf,
} from "../presentation.ts";
import { domainOf, groupDomain, groupKey, groupLabel, groupable } from "../query.ts";
import { serverMessage } from "../serverMessage.ts";
import { Icon } from "../ui.tsx";
import { useAggregate } from "../useAggregate.ts";
import {
  actionsOn,
  canMove,
  governedNames,
  initialOption,
  isGoverned,
  moveRecord,
  namedQuestionOf,
  notForRecord,
  questionOf,
} from "../workflow.ts";
import { AggState } from "./AggState.tsx";
import { BoardCard, cardTitle, usePresentCtx, type NextStep } from "./BoardCard.tsx";
import {
  boardLayout,
  columnTotals,
  draggableBy,
  FOLD_ABOVE,
  isFolded,
  isTerminal,
  mainMoneyOf,
  quickPlan,
  readFold,
  rowSums,
  showsSum,
  sumText,
  currencyGroupOf,
  toggleFold,
  type FoldPrefs,
} from "./board.ts";
import { lockOf } from "../recordLayout.ts";
import type { ViewProps } from "./types.ts";

export { columnTotals } from "./board.ts";

/**
 * The groups of the board's totals: the column field and, when money is summed per currency, the
 * field that tells it. The server refuses a field named twice, so a board grouped by that field
 * itself (journal entries by journal) asks for it once.
 */
export const boardGroups = (gf: FieldMeta, split: string | undefined) => [
  gf.kind === "date" ? { field: gf.name, bucket: "month" as const } : { field: gf.name },
  ...(split && split !== gf.name ? [{ field: split }] : []),
];

/** The field the board is grouped by: the person's choice, else a status, else the first groupable. */
export function kanbanField(
  fields: FieldMeta[],
  chosen: string | undefined,
  model?: ModelMeta,
): FieldMeta | undefined {
  const g = groupable(fields);
  // Grouped by its own name, every record has a column of its own (U138).
  const own = model ? titleFieldsOf(model)[0] : undefined;
  return (
    g.find((f) => f.name === chosen) ??
    g.find((f) => isState(f)) ??
    g.find((f) => f.kind === "select") ??
    g.find((f) => f.kind === "ref" && f.name !== own) ??
    g.find((f) => f.kind === "bool") ??
    g[0]
  );
}

function defaultsFor(f: FieldMeta, key: string): Record<string, unknown> {
  if (key === "") return {};
  if (f.kind === "bool") return { [f.name]: key === "true" };
  if (f.kind === "date") return { [f.name]: `${key}-01` };
  return { [f.name]: key };
}

/** Cards a column asks for at first, and each time "Load more" is used. */
export const COLUMN_PAGE = 40;

const nextMonth = (key: string): string => {
  const [y, m] = key.split("-").map(Number) as [number, number];
  return m === 12 ? `${y + 1}-01-01` : `${y}-${String(m + 1).padStart(2, "0")}-01`;
};

/** The server conditions that select the cards of one column. */
export function columnFilter(f: FieldMeta, key: string): ServerFilter[] {
  if (key === "") return [{ field: f.name, op: "is_null", value: true }];
  if (f.kind === "bool") return [{ field: f.name, op: "eq", value: key === "true" }];
  if (f.kind === "date")
    return [
      { field: f.name, op: "gte", value: `${key}-01` },
      { field: f.name, op: "lt", value: nextMonth(key) },
    ];
  return [{ field: f.name, op: "eq", value: key }];
}

type ColumnState = {
  rows: Row[];
  total: number;
  loading: boolean;
  error?: string;
  /** Cards of the last answer that a later answer of another column took over (`withAnswer`). */
  gone?: number;
};

/**
 * The columns with the answer of column `key` in. Columns answer one by one, so after a move the new
 * column can answer while the old one still holds the card: what an answer holds is in its column and
 * leaves every other one, which would otherwise show the card a second time.
 */
function withAnswer(cols: Record<string, ColumnState>, key: string, rows: Row[], total: number) {
  const here = new Set(rows.map((r) => r.id));
  const next: Record<string, ColumnState> = {};
  for (const [k, col] of Object.entries(cols)) {
    const kept = col.rows.filter((r) => !here.has(r.id));
    const moved = col.rows.length - kept.length;
    next[k] = moved ? { ...col, rows: kept, gone: (col.gone ?? 0) + moved } : col;
  }
  next[key] = { rows, total, loading: false };
  return next;
}

/**
 * The cards of each column from `<model>.search`, one page per column (D4): a column asks for its
 * first cards and again for more when "Load more" raises its limit. Columns refetch after any
 * write, when the search changes and, when the order is one the language decides (`byLocale`),
 * when the locale changes (the server sorts them in the collation of the locale it is told); the
 * cards already shown stay until the new ones arrive, or until another column's answer shows them.
 */
function useColumnCards(opts: {
  enabled: boolean;
  model: string;
  base: ServerFilter[];
  order: { field: string; dir: "asc" | "desc" }[];
  byLocale: boolean;
  field: FieldMeta | undefined;
  keys: string[];
  folded: string[];
  limits: Record<string, number>;
}) {
  const d = useData();
  const { locale } = useI18n();
  const { enabled, model, base, order, byLocale, field, keys, folded, limits } = opts;
  const [cols, setCols] = useState<Record<string, ColumnState>>({});
  const seen = useRef(new Map<string, string>());
  const seq = useRef(0);
  // Every command carries `?lang=` and `Accept-Language` (api.ts `send`). In the body, `search()`
  // adds the `lang` that picks the collation only with an `order`, so the locale is part of the
  // query for cards sorted by text and for nothing else. (`aggregate()`, which gives the counts of
  // the columns, always adds it; that is not asked again either, see the docs on the language.)
  const baseSig = JSON.stringify([
    model,
    base,
    order,
    field?.name,
    d.mutations,
    byLocale ? locale : null,
  ]);
  const [attempt, setAttempt] = useState(0);

  useEffect(() => {
    // A new search or a write starts every column over; a limit change only its own.
    seen.current.clear();
    seq.current++;
    if (!enabled) setCols({});
  }, [baseSig, enabled, attempt]);

  useEffect(() => {
    if (!enabled || !field) return;
    const token = d.token;
    const round = seq.current;
    for (const key of keys) {
      if (folded.includes(key)) continue;
      const limit = limits[key] ?? COLUMN_PAGE;
      const sig = `${round}:${limit}`;
      if (seen.current.get(key) === sig) continue;
      seen.current.set(key, sig);
      setCols((c) => ({
        ...c,
        [key]: {
          rows: c[key]?.rows ?? [],
          total: c[key]?.total ?? 0,
          loading: true,
          gone: c[key]?.gone,
        },
      }));
      void search(token, model, {
        filter: [...base, ...columnFilter(field, key)],
        order,
        limit,
      }).then((r) => {
        if (round !== seq.current) return;
        setCols((c) =>
          "error" in r
            ? {
                ...c,
                [key]: {
                  rows: c[key]?.rows ?? [],
                  total: c[key]?.total ?? 0,
                  loading: false,
                  error: r.error,
                  gone: c[key]?.gone,
                },
              }
            : withAnswer(c, key, r.rows, r.total),
        );
      });
    }
    // baseSig stands for the search; limits and keys are listed.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [
    enabled,
    baseSig,
    attempt,
    keys.join("\u0001"),
    folded.join("\u0001"),
    JSON.stringify(limits),
  ]);

  return { cols, retry: () => setAttempt((n) => n + 1) };
}

/** The quick form of a column: what was typed, and why it cannot be saved yet. */
type Quick = {
  key: string;
  values: Record<string, Edit>;
  errors: Record<string, string>;
  /** Text typed into a picker that picks no record yet: no card is added meanwhile (U194). */
  kept?: Record<string, string | undefined>;
  /** The server's refusal, worded when drawn so that it follows a language switch (D9). */
  error?: Wording;
  busy?: boolean;
};

/**
 * A card just made with the quick form: shown first in its column until the search changes or the
 * next write (a move would otherwise leave a stale copy on top of the column it left).
 */
type Fresh = { key: string; row: Row; mutation: number };

const SWIPE_PX = 56;

/**
 * A board (D4): one column per value of the grouping, counts and sums from one aggregate, cards one
 * page per column. Cards follow the card layout; a ⋯ menu (a long press on a touch screen) moves a
 * card, and a governed board (D48) puts the next step of each card on a small button. Cards are
 * dragged only between the values of a select or a yes/no, never between refs (B9). A finished
 * column with many cards starts folded. On a phone the board shows one column at a time behind a
 * strip of stages with their counts; a swipe goes to the next stage.
 */
export function KanbanView(p: ViewProps) {
  const d = useData();
  const { fields, model } = p;
  const gf = kanbanField(fields, p.state.group[0], model);
  // Group by Sign's read-only status while actions still target the governed state.
  const grouping = useMemo(() => {
    if (
      model.name !== "sign_request" ||
      gf?.name !== "state" ||
      !model.fields.some((f) => f.name === "request_status")
    )
      return gf;
    return { ...gf, name: "request_status", options: [...(gf.options ?? []), "revoked"] };
  }, [model, gf]);
  const server = p.server;
  const phone = useMedia(PHONE_QUERY);
  const ctx = usePresentCtx(d.models.get(model.name)?.module.id);
  const money1 = useMemo(() => mainMoneyOf(model, fields), [model, fields]);
  const layout = useMemo(() => boardLayout(model, fields, gf), [model, fields, gf]);
  const foldKey = `obop-fold:${model.name}:${gf?.name}`;
  const [fold, setFoldPrefs] = useState<FoldPrefs>(() => readFold(readPref<unknown>(foldKey, [])));
  useEffect(() => setFoldPrefs(readFold(readPref<unknown>(foldKey, []))), [foldKey]);
  const [dragging, setDragging] = useState<string | null>(null);
  const [over, setOver] = useState<string | null>(null);
  const [quick, setQuick] = useState<Quick | null>(null);
  const [fresh, setFresh] = useState<Fresh | null>(null);
  const [busyId, setBusyId] = useState<string | null>(null);
  // A card dropped on a column whose action asks for input first (`ui.needs`, a lost reason).
  const [asking, setAsking] = useState<{ row: Row; action: Command } | null>(null);
  const [stage, setStage] = useState<string | null>(null);
  const board = useRef<HTMLDivElement | null>(null);
  // The room the board has for its columns, measured: where they all fit, none folds by itself.
  const [boardEl, setBoardEl] = useState<HTMLDivElement | null>(null);
  const attach = useCallback((el: HTMLDivElement | null) => {
    board.current = el;
    setBoardEl(el);
  }, []);
  const [room, setRoom] = useState(0);
  useEffect(() => {
    if (!boardEl || typeof ResizeObserver !== "function") return;
    const watch = new ResizeObserver(([e]) => setRoom(Math.round(e!.contentRect.width)));
    watch.observe(boardEl);
    return () => watch.disconnect();
  }, [boardEl]);
  const pendingFocus = useRef<{ id: string; col: number } | null>(null);
  const swipe = useRef<{ x: number; y: number } | null>(null);
  useEffect(() => {
    const want = pendingFocus.current;
    if (!want) return;
    const el = board.current?.querySelector<HTMLElement>(
      `[data-col="${want.col}"] [data-card="${want.id}"]`,
    );
    if (el) {
      pendingFocus.current = null;
      el.focus();
    }
  });
  const [limits, setLimits] = useState<Record<string, number>>({});
  // A new search drops the card made a moment ago from the top of its column.
  const searchSig = JSON.stringify([model.name, server?.filter, gf?.name, p.state.facets]);
  useEffect(() => setFresh(null), [searchSig]);
  useEffect(() => {
    if (fresh && d.mutations > fresh.mutation) setFresh(null);
    // only when a write happens
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [d.mutations]);
  // The new card scrolls into view once it is drawn.
  useEffect(() => {
    if (!fresh) return;
    board.current
      ?.querySelector<HTMLElement>(`[data-card="${fresh.row.id}"]`)
      ?.scrollIntoView({ block: "nearest", inline: "nearest" });
  }, [fresh]);

  // Server mode (D4): counts and sums per column from one aggregate, cards one page per column.
  // Money is summed per currency: the record's own, or the one its journal or company is in.
  const split = useMemo(() => currencyGroupOf(model, money1), [model, money1]);
  if (split?.to) d.store.peek(split.to);
  const currencyOfKey = (value: unknown): string | undefined =>
    split?.field === "currency"
      ? (value as string | undefined)
      : currencyOf({ id: "", [split?.field ?? ""]: value } as Row, model, ctx, money1);
  const agg = useAggregate({
    enabled: !!server && !!gf,
    model: model.name,
    filter: server?.filter ?? [],
    groupBy: grouping ? boardGroups(grouping, split?.field) : [],
    measures: money1 ? [{ op: "count" }, { op: "sum", field: money1.name }] : [{ op: "count" }],
  });
  const totals = useMemo(
    () =>
      grouping && server
        ? columnTotals(agg.groups, grouping, money1, getCurrency(), (k) =>
            currencyOfKey(split ? k[split.field] : undefined),
          )
        : null,
    // `version` brings the rows a `currency_from` path reads.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [grouping, server, agg.groups, money1, split, d.version],
  );

  const clientRows = p.rows;
  const keys = useMemo(() => {
    if (!grouping) return [];
    if (!server) return groupDomain(grouping, clientRows, d.lookup);
    const present = [...(totals?.keys() ?? [])];
    return domainOf(grouping, present, d.lookup);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [grouping, server, clientRows, totals, d.version, d.lang, d.locale]);
  const countOf = (key: string) =>
    server
      ? (totals?.get(key)?.count ?? 0)
      : gf
        ? clientRows.filter((r) => groupKey(gf, r) === key).length
        : 0;
  const finished = (key: string) => !!gf && isTerminal(model, gf, key);
  // Columns of 15rem with 0.75rem between them (kanban.css); an unmeasured board counts as narrow.
  const rem = parseFloat(getComputedStyle(document.documentElement).fontSize) || 16;
  const fits = room >= (keys.length * 15.75 - 0.75) * rem;
  const foldsItself = (k: string) => !fits && finished(k) && countOf(k) > FOLD_ABOVE;
  const foldedKeys = phone ? [] : keys.filter((k) => isFolded(fold, k, foldsItself(k)));
  // On a phone one stage shows: the chosen one, else the first that has cards.
  const active =
    stage !== null && keys.includes(stage)
      ? stage
      : (keys.find((k) => countOf(k) > 0 && !finished(k)) ?? keys[0] ?? "");
  // Until the person sorts, the cards come as in the gallery and the list: newest first (U205).
  const order = server?.order.length ? server.order : defaultOrder(model);
  // Only a text, a select or a ref sorts differently from one language to another; a number the
  // server hands out does not.
  const byLocale = order.some((o) => {
    const f = model.fields.find((x) => x.name === o.field);
    return !!f && !f.sequence && ["text", "longtext", "select", "ref"].includes(f.kind);
  });
  const { cols, retry: retryColumns } = useColumnCards({
    enabled: !!server && !!gf && agg.loaded && !agg.error,
    model: model.name,
    base: server?.filter ?? [],
    order,
    byLocale,
    field: grouping,
    keys,
    folded: phone ? keys.filter((k) => k !== active) : foldedKeys,
    limits,
  });
  /** Every card on screen: the loaded pages (server) or the records (browser). */
  const rows = useMemo(() => {
    const all = server ? keys.flatMap((k) => cols[k]?.rows ?? []) : clientRows;
    return fresh && !all.some((r) => r.id === fresh.row.id) ? [fresh.row, ...all] : all;
  }, [server, keys, cols, clientRows, fresh]);
  if (!gf) return null;
  if (server && (agg.error || !agg.loaded))
    return (
      <AggState agg={agg}>
        <></>
      </AggState>
    );

  // A governed board (D48) moves cards only along declared actions the person may run.
  const governed = isGoverned(model, gf);
  const canDrag =
    draggableBy(gf) && (governed ? actionsOn(model, gf.name).length > 0 : p.canUpdate);
  const noun = p.title;
  /** Why a card's ungoverned column field is fixed: its record is frozen (D77 guard), or "". */
  const frozenFor = (r: Row): string => {
    const lock = lockOf(model, r);
    return lock && !lock.mutable.has(gf.name) ? lock.message : "";
  };
  const titleOfRow = (r: Row) => cardTitle(model, r, layout, ctx);
  /** Whether the card being dragged (or the given one) may go to column `key`. */
  const may = (id: string | null, key: string) => {
    if (!id) return { ok: true, reason: "" };
    const row = rows.find((r) => r.id === id);
    if (!row) return { ok: true, reason: "" };
    // A frozen record (D77 guard) keeps an ungoverned column field; the server refuses the update.
    const frozen = !governed && frozenFor(row);
    if (frozen) return { ok: false, reason: frozen };
    if (!governed) return { ok: true, reason: "" };
    // The card itself decides between two actions that lead the same way, or refuses one (D92).
    const m = canMove(model, gf, row[gf.name] as string, key, noun, row);
    return { ok: m.allowed || m.current, reason: m.reason };
  };

  const setFold = (key: string) => {
    const next = toggleFold(fold, key, foldsItself(key));
    setFoldPrefs(next);
    writePref(foldKey, next);
  };

  async function move(id: string, key: string) {
    if (!gf || !canDrag) return;
    const row = rows.find((r) => r.id === id);
    if (!row || groupKey(gf, row) === key) return;
    if (key === "" && gf.required)
      return d.notify(t("{field} is required", { field: fieldTitle(gf) }), "error");
    if (governed) {
      const m = may(id, key);
      if (!m.ok) return d.notify(m.reason, "error");
      // An action that needs input the card does not have asks for it, as its button does (D95).
      const step = canMove(model, gf, row[gf.name] as string, key, noun, row).action;
      if (step?.ui?.needs?.some((n) => isEmpty(row[n]))) return setAsking({ row, action: step });
      // A drop asks what the action's button asks: its confirm, or a step with no way back (#102).
      const question = step && questionOf(model, step);
      if (question && !(await d.confirm(question, actionTitle(step), t("Cancel")))) return;
      const out = await moveRecord(d.run, model, gf, row, key, noun);
      if (out.kind === "approval") notifySent(d.notify, out.planId);
      else if (out.kind === "error") d.notify(out.message, "error");
      return;
    }
    const value = key === "" ? null : gf.kind === "bool" ? key === "true" : key;
    const err = await p.update(id, { [gf.name]: value });
    if (err) d.notify(err(), "error");
  }
  const drop = (e: DragEvent, key: string) => {
    e.preventDefault();
    setOver(null);
    const id = e.dataTransfer.getData("text/plain");
    if (id) void move(id, key);
  };

  /** The next step of a card on a governed board: its primary action, as the record panel has it. */
  const nextOf = (r: Row): NextStep | undefined => {
    if (!governed) return undefined;
    const a = nextActions(model, r).primary;
    if (!a || notForRecord(model, a, r)) return undefined;
    const name = actionTitle(a);
    return {
      label: name,
      approval: a.needs_approval,
      busy: busyId === r.id,
      run: () => {
        // An action that needs input the card does not have opens the record (D95 `needs`).
        if (a.ui?.needs?.some((n) => isEmpty(r[n]))) return p.onOpen(r.id);
        void (async () => {
          const question = questionOf(model, a);
          if (question && !(await d.confirm(question, name, t("Cancel")))) return;
          setBusyId(r.id);
          if (a.field === gf.name && a.to) {
            const out = await moveRecord(d.run, model, gf, r, a.to, noun);
            setBusyId(null);
            if (out.kind === "ok") d.notify(actionDone(a) ?? t("{name} done", { name }));
            else if (out.kind === "approval") notifySent(d.notify, out.planId);
            else d.notify(out.message, "error");
            return;
          }
          const reply = await d.run(a.id, { id: r.id });
          setBusyId(null);
          if (reply.kind === "ok") d.notify(actionDone(a) ?? t("{name} done", { name }));
          else if (reply.kind === "approval") notifySent(d.notify, reply.planId);
          else d.notify(serverMessage(reply.message), "error");
        })();
      },
    };
  };

  /** The ⋯ menu of a card: every other column, the ones it cannot go to greyed out with why,
   *  plus the danger actions (cancel, refuse…) that the record panel puts in "More actions". */
  const menuOf = (r: Row, key: string): MenuItem[] => {
    const items: MenuItem[] = [];
    if (canDrag) {
      const targets = keys.filter((k) => k !== key && (k !== "" || !gf.required));
      const frozen = governed ? "" : frozenFor(r);
      if (targets.length) {
        items.push(
          { heading: t("Move to…") },
          ...targets.map((k): MenuItem => {
            const m = governed ? canMove(model, gf, r[gf.name] as string, k, noun, r) : null;
            return {
              label: `${groupLabel(gf, k, d.lookup)}${m?.allowed && m.needsApproval ? " *" : ""}`,
              disabled: frozen ? true : m ? !m.allowed : false,
              description: frozen || (m && !m.allowed ? m.reason : undefined),
              onSelect: () => void move(r.id, k),
            };
          }),
        );
      }
    }
    const { danger } = nextActions(model, r);
    if (danger.length) {
      if (items.length) items.push("separator");
      for (const a of danger) {
        const reason = notForRecord(model, a, r);
        items.push({
          label: actionTitle(a),
          danger: true,
          disabled: !!reason,
          description: reason || undefined,
          onSelect: () => {
            // An action that needs input opens the ActionDialog, same as a drag does.
            if (a.ui?.needs?.some((n) => isEmpty(r[n]))) return setAsking({ row: r, action: a });
            const name = cardTitle(model, r, layout, ctx);
            const question = namedQuestionOf(model, a, actionTitle(a), name);
            void (async () => {
              if (question && !(await d.confirm(question, actionTitle(a), t("Cancel")))) return;
              setBusyId(r.id);
              const reply =
                a.field === gf.name && a.to
                  ? await moveRecord(d.run, model, gf, r, a.to, noun)
                  : await d.run(a.id, { id: r.id });
              setBusyId(null);
              if (reply.kind === "ok") d.notify(actionDone(a) ?? t("{name} done", { name }));
              else if (reply.kind === "approval") notifySent(d.notify, reply.planId);
              else d.notify(serverMessage("message" in reply ? reply.message : ""), "error");
            })();
          },
        });
      }
    }
    return items;
  };

  // ---- quick create ----

  const governedSet = governedNames(model);
  const presetFor = (key: string) =>
    newDefaults(model, {
      facets: p.state.facets,
      route: defaultsFor(gf, key),
      instanceCurrency: getCurrency(),
    });
  const planFor = (key: string) => quickPlan(model, fields, presetFor(key));
  // The currency a quick form reads its amounts in: the one its values or the column give, else the
  // one of the journal or company they name (`ui.currency_from`), else the instance's.
  const quickCurrency = (values: Record<string, unknown>) =>
    currencyOf({ id: "", ...values } as Row, model, {
      ...ctx,
      rowOf: (m, id) => d.store.peek(m)?.find((r) => r.id === id),
    }) ?? getCurrency();
  const quickCurrencyNow = (q: { key: string; values: Record<string, Edit> }) =>
    quickCurrency({
      ...presetFor(q.key),
      ...Object.fromEntries(Object.entries(q.values).filter(([, v]) => v !== "")),
    });
  const startQuick = (key: string) => {
    const plan = planFor(key);
    if (plan.full) return p.newWith(presetFor(key));
    const values: Record<string, Edit> = {};
    const preset = presetFor(key);
    for (const f of plan.fields) values[f.name] = toEdit(f, preset[f.name], quickCurrency(preset));
    setQuick({ key, values, errors: {} });
  };
  const quickTitle = (key: string) => planFor(key).fields.find((f) => f.kind === "text");

  async function submitQuick() {
    if (!quick || !gf) return;
    const plan = planFor(quick.key);
    const preset = presetFor(quick.key);
    const title = plan.fields.find((f) => f.kind === "text");
    // A name typed into a picker and not picked is not left out of the card (U194).
    const loose = plan.fields.find((f) => quick.kept?.[f.name]);
    if (loose) {
      const errors = { [loose.name]: notChosen(quick.kept![loose.name]!) };
      return setQuick({ ...quick, errors, error: undefined });
    }
    // Nothing typed at all: the form closes, as Escape would.
    if (plan.fields.every((f) => isEmpty(quick.values[f.name]) || quick.values[f.name] === false))
      return setQuick(null);
    const body: Record<string, unknown> = { ...preset };
    const errors: Record<string, string> = {};
    const currency = quickCurrencyNow(quick);
    for (const f of plan.fields) {
      const r = fromEdit(f, quick.values[f.name] ?? "", currency);
      if ("error" in r) errors[f.name] = r.error;
      else if (r.value !== null) body[f.name] = r.value;
    }
    if (Object.keys(errors).length) return setQuick({ ...quick, errors, error: undefined });
    for (const f of model.fields)
      if (f.computed || f.sequence || governedSet.has(f.name)) delete body[f.name];
    setQuick({ ...quick, busy: true, errors: {}, error: undefined });
    const r = await d.run(`${model.name}.create`, body);
    if (r.kind === "ok") {
      const row = r.value as Row;
      // `d` is the context of the render that sent it: the create itself was the next write.
      if (row?.id) setFresh({ key: quick.key, row, mutation: d.mutations + 1 });
      // The form stays for the next card, emptied but for what the column fills in.
      const values: Record<string, Edit> = {};
      for (const f of plan.fields)
        // Every field starts again from its default; only the column's own value stays (preset).
        values[f.name] = f === title ? "" : toEdit(f, preset[f.name], quickCurrency(preset));
      setQuick({ key: quick.key, values, errors: {} });
      return;
    }
    if (r.kind === "approval") {
      notifySent(d.notify, r.planId);
      return setQuick(null);
    }
    // The server's words, made a sentence for a person (B10); shown in the form, not only a toast.
    setQuick({ ...quick, busy: false, error: () => serverMessage(r.message) });
  }

  // ---- keyboard ----

  const cardKey = (e: KeyboardEvent, row: Row, key: string, index: number) => {
    const focus = (c: number, i: number) => {
      const cards = board.current?.querySelectorAll<HTMLElement>(`[data-col="${c}"] [data-card]`);
      cards?.[Math.min(i, cards.length - 1)]?.focus();
    };
    const col = keys.indexOf(key);
    if (e.key === "Enter") {
      e.preventDefault();
      p.onOpen(row.id);
    } else if (e.key === "ArrowDown") {
      e.preventDefault();
      focus(col, index + 1);
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      focus(col, Math.max(0, index - 1));
    } else if ((e.key === "ArrowRight" || e.key === "ArrowLeft") && !phone) {
      e.preventDefault();
      const to = col + (e.key === "ArrowRight" ? 1 : -1);
      if (to < 0 || to >= keys.length) return;
      if (e.shiftKey && canDrag) {
        // The card reappears in its new column once the board has asked again: focus it then.
        pendingFocus.current = { id: row.id, col: to };
        setTimeout(() => (pendingFocus.current = null), 5000);
        void move(row.id, keys[to]!);
      } else focus(to, index);
    }
  };

  // ---- one column ----

  const loadedOf = (key: string) =>
    server ? (cols[key]?.rows ?? []) : clientRows.filter((r) => groupKey(gf, r) === key);
  const sumsOf = (key: string, loaded = loadedOf(key)) =>
    server
      ? totals?.get(key)?.sums
      : rowSums(loaded, money1, getCurrency(), (r) => currencyOf(r, model, ctx, money1));
  // Where one column shows a total, the others keep its line, so that the heads stay level.
  const anyTotal = !!money1 && keys.some((k) => showsSum(sumsOf(k)));

  const column = (key: string, col: number, solo: boolean) => {
    const loaded = loadedOf(key);
    const isFresh = fresh?.key === key;
    const cards =
      isFresh && fresh ? [fresh.row, ...loaded.filter((r) => r.id !== fresh.row.id)] : loaded;
    const count = server ? (totals?.get(key)?.count ?? 0) : loaded.length;
    const sums = sumsOf(key, loaded);
    // A card that just left for another column is not one that is still to be loaded.
    const more = server ? count - loaded.length - (cols[key]?.gone ?? 0) : 0;
    const isFolded = !solo && foldedKeys.includes(key);
    const name = groupLabel(gf, key, d.lookup);
    const done = finished(key);
    const blocked = !!dragging && !may(dragging, key).ok;
    const canAdd = p.canCreate && !isFolded && (!governed || key === initialOption(gf));
    const titleField = quickTitle(key);
    return (
      <section
        key={key || "none"}
        data-col={col}
        id={solo ? panelId("kstage") : undefined}
        role={solo ? "tabpanel" : "region"}
        aria-labelledby={solo ? tabId("kstage", key || "none") : undefined}
        className={`kcol${over === key ? " over" : ""}${isFolded ? " folded" : ""}${blocked ? " blocked" : ""}${solo ? " solo" : ""}`}
        title={blocked ? may(dragging, key).reason : undefined}
        aria-label={
          solo
            ? undefined
            : t("{name}, {count, plural, one {# card} other {# cards}}", { name, count })
        }
        onDragOver={(e) => {
          if (!canDrag) return;
          if (!may(dragging, key).ok) {
            e.dataTransfer.dropEffect = "none";
            return;
          }
          e.preventDefault();
          setOver(key);
        }}
        onDragLeave={() => setOver((o) => (o === key ? null : o))}
        onDrop={(e) => canDrag && drop(e, key)}
        onTouchStart={
          solo
            ? (e: TouchEvent) => {
                const t0 = e.touches[0];
                swipe.current = t0 ? { x: t0.clientX, y: t0.clientY } : null;
              }
            : undefined
        }
        onTouchEnd={
          solo
            ? (e: TouchEvent) => {
                const s = swipe.current;
                const t1 = e.changedTouches[0];
                swipe.current = null;
                if (!s || !t1) return;
                const dx = t1.clientX - s.x;
                const dy = t1.clientY - s.y;
                if (Math.abs(dx) < SWIPE_PX || Math.abs(dx) < Math.abs(dy) * 1.5) return;
                const rtl = getComputedStyle(e.currentTarget).direction === "rtl";
                const step = dx < 0 !== rtl ? 1 : -1;
                const to = keys[col + step];
                if (to !== undefined) setStage(to);
              }
            : undefined
        }
      >
        <header>
          <div className="khead-row">
            {!solo && (
              <button
                className="foldbtn"
                aria-expanded={!isFolded}
                aria-label={isFolded ? t("Unfold {name}", { name }) : t("Fold {name}", { name })}
                onClick={() => setFold(key)}
              >
                <Icon name={isFolded ? "chevron-right" : "chevron-down"} size={13} />
              </button>
            )}
            {/* On a phone the strip of stages above names the stage and counts it. */}
            {!solo && (
              <>
                <b className="kname">
                  {gf.kind === "select" ? (
                    key ? (
                      <Cell field={gf} value={key} />
                    ) : (
                      <span className="badge t-neutral">{t("None")}</span>
                    )
                  ) : (
                    name
                  )}
                </b>
                <span className="count">{count}</span>
              </>
            )}
            {solo && !isFolded && money1 && showsSum(sums) && (
              <ColumnSum sums={sums!} field={money1} />
            )}
            <span className="grow" />
            {canAdd &&
              (solo ? (
                <button
                  className="btn small kadd"
                  aria-label={t("Add a card to {name}", { name })}
                  onClick={() => startQuick(key)}
                >
                  <Icon name="plus" size={14} />
                  {t("Add")}
                </button>
              ) : (
                <button
                  className="icon-btn"
                  aria-label={t("Add a card to {name}", { name })}
                  onClick={() => startQuick(key)}
                >
                  <Icon name="plus" size={14} />
                </button>
              ))}
          </div>
          {!solo && !isFolded && money1 && showsSum(sums) && (
            <ColumnSum sums={sums!} field={money1} />
          )}
          {!solo && !isFolded && anyTotal && !showsSum(sums) && (
            <span className="sum" aria-hidden="true">
              &nbsp;
            </span>
          )}
        </header>
        {!isFolded && quick?.key === key && (
          <form
            className="quick"
            noValidate
            onSubmit={(e) => {
              e.preventDefault();
              // A record made from a picker of this form submits its own form, not this one.
              if (e.target !== e.currentTarget) return;
              void submitQuick();
            }}
            onKeyDown={(e) => {
              if (e.key === "Escape") {
                e.stopPropagation();
                setQuick(null);
              }
            }}
          >
            {planFor(key).fields.map((f, i) => {
              const err = quick.errors[f.name];
              const errId = `kq-${model.name}-${f.name}-err`;
              const set = (v: Edit) =>
                setQuick((q) =>
                  q
                    ? {
                        ...q,
                        values: { ...q.values, [f.name]: v },
                        errors: { ...q.errors, [f.name]: "" },
                      }
                    : q,
                );
              if (f === titleField)
                return (
                  <div key={f.name} className="qfield">
                    <input
                      autoFocus
                      aria-label={t("New {field}", { field: inSentence(fieldTitle(f)) })}
                      aria-invalid={err ? true : undefined}
                      aria-describedby={err ? errId : undefined}
                      aria-required={f.required || undefined}
                      placeholder={t("{field}…", { field: fieldTitle(f) })}
                      value={String(quick.values[f.name] ?? "")}
                      onChange={(e) => set(e.target.value)}
                    />
                    {err && (
                      <small className="error" id={errId}>
                        {err}
                      </small>
                    )}
                  </div>
                );
              const id = `kq-${model.name}-${f.name}`;
              return (
                <div key={f.name} className="qfield">
                  <label htmlFor={id}>
                    {fieldTitle(f)}
                    {f.required && <span aria-hidden="true"> *</span>}
                  </label>
                  <FieldInput
                    field={f}
                    id={id}
                    compact
                    autoFocus={i === 0}
                    value={quick.values[f.name] ?? toEdit(f, undefined)}
                    invalid={!!err}
                    describedBy={err ? errId : undefined}
                    currency={quickCurrencyNow(quick)}
                    onChange={set}
                    kept={quick.kept?.[f.name]}
                    onKeep={(text) =>
                      setQuick((q) =>
                        q
                          ? {
                              ...q,
                              kept: { ...q.kept, [f.name]: text ?? undefined },
                              // The message that said the name was not chosen goes with the name.
                              errors:
                                text === null && q.kept?.[f.name]
                                  ? { ...q.errors, [f.name]: "" }
                                  : q.errors,
                            }
                          : q,
                      )
                    }
                  />
                  {err && (
                    <small className="error" id={errId}>
                      {err}
                    </small>
                  )}
                </div>
              );
            })}
            {quick.error && (
              <p className="error banner" role="alert">
                {quick.error()}
              </p>
            )}
            <div className="actionrow">
              <button type="submit" className="btn small primary" disabled={quick.busy}>
                {t("Add")}
              </button>
              <button
                type="button"
                className="btn small"
                onClick={() => {
                  const preset = presetFor(key);
                  const typed: Record<string, unknown> = {};
                  for (const f of planFor(key).fields) {
                    const r = fromEdit(f, quick.values[f.name] ?? "", quickCurrencyNow(quick));
                    if ("value" in r && r.value !== null) typed[f.name] = r.value;
                  }
                  setQuick(null);
                  p.newWith({ ...preset, ...typed });
                }}
              >
                {t("Edit")}
              </button>
              <span className="grow" />
              <button
                type="button"
                className="icon-btn"
                aria-label={t("Close")}
                onClick={() => setQuick(null)}
              >
                <Icon name="close" size={14} />
              </button>
            </div>
          </form>
        )}
        {!isFolded &&
          cards.map((r, i) => {
            const title = titleOfRow(r);
            return (
              <BoardCard
                key={r.id}
                model={model}
                fields={fields}
                row={r}
                layout={layout}
                ctx={ctx}
                title={title}
                selected={r.id === p.selectedId}
                fresh={isFresh && fresh?.row.id === r.id}
                finished={done}
                draggable={canDrag && !phone}
                dragging={dragging === r.id}
                menu={menuOf(r, key)}
                menuLabel={t("Move {name} to", { name: title })}
                next={nextOf(r)}
                onOpen={() => p.onOpen(r.id)}
                onKeyDown={(e) => cardKey(e, r, key, i)}
                onDragStart={(e) => {
                  e.dataTransfer.setData("text/plain", r.id);
                  e.dataTransfer.effectAllowed = "move";
                  setDragging(r.id);
                }}
                onDragEnd={() => setDragging(null)}
              />
            );
          })}
        {!isFolded && more > 0 && (
          <button
            className="btn small kmore"
            disabled={cols[key]?.loading}
            onClick={() =>
              setLimits((l) => ({ ...l, [key]: (l[key] ?? COLUMN_PAGE) + COLUMN_PAGE }))
            }
          >
            {cols[key]?.loading ? t("Loading…") : t("Load more ({count} left)", { count: more })}
          </button>
        )}
        {!isFolded && cols[key]?.error && (
          <p className="kempty" role="alert">
            {serverMessage(cols[key]!.error)}{" "}
            <button className="linkbtn" onClick={retryColumns}>
              {t("Try again")}
            </button>
          </p>
        )}
        {!isFolded && count === 0 && cards.length === 0 && quick?.key !== key && (
          <p className="kempty">
            {canDrag && !phone ? t("Nothing here. Drop a card.") : t("Nothing here.")}
          </p>
        )}
      </section>
    );
  };

  const label = t("{model} board by {field}", { model: p.title, field: fieldTitle(gf) });

  if (phone)
    return (
      <div className="kanban phone" ref={attach} role="group" aria-label={label}>
        <div className="kstages">
          <Tabs
            label={fieldTitle(gf)}
            idPrefix="kstage"
            value={active || "none"}
            onChange={(v) => setStage(v === "none" ? "" : v)}
            tabs={keys.map((k) => ({
              id: k || "none",
              label: groupLabel(gf, k, d.lookup),
              count: countOf(k),
            }))}
          />
        </div>
        {column(active, keys.indexOf(active), true)}
      </div>
    );

  /** The action of a card dropped where it asks for input, run with what was typed. */
  async function runAsked(values: Record<string, unknown>) {
    if (!asking) return;
    const { row, action } = asking;
    setAsking(null);
    const name = actionTitle(action);
    setBusyId(row.id);
    const reply = await d.run(action.id, { id: row.id, ...values });
    setBusyId(null);
    if (reply.kind === "ok") d.notify(actionDone(action) ?? t("{name} done", { name }));
    else if (reply.kind === "approval") notifySent(d.notify, reply.planId);
    else d.notify(serverMessage(reply.message), "error");
  }

  return (
    <>
      <div className="kanban" ref={attach} role="group" aria-label={label}>
        {keys.map((key, col) => column(key, col, false))}
      </div>
      {asking && (
        <ActionDialog
          action={asking.action}
          label={actionTitle(asking.action)}
          needs={(asking.action.ui?.needs ?? [])
            .map((n) => model.fields.find((f) => f.name === n))
            .filter((f): f is FieldMeta => !!f)}
          question={questionOf(model, asking.action)}
          danger={!!asking.action.ui?.danger}
          currency={currencyOf(asking.row, model, ctx)}
          onCancel={() => setAsking(null)}
          onConfirm={(values) => void runAsked(values)}
        />
      )}
    </>
  );
}

/** The sum at the head of a column; amounts in several currencies on one line with the rest folded. */
function ColumnSum({ sums, field }: { sums: Map<string, number>; field: FieldMeta }) {
  const parts = field.kind === "money" ? [...sums].filter(([, n]) => n !== 0) : [];
  return (
    <span className="sum" title={t("Sum of {field}", { field: fieldTitle(field) })}>
      {parts.length > 1 ? <MoneySums parts={parts} /> : sumText(sums, field)}
    </span>
  );
}
