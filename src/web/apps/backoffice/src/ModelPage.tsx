import { selectedPeriodDay } from "./views/gridModel.ts";
import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { fmt, getCurrency, inSentence, t } from "@obop/ui";
import { sentText } from "./approvals/sent.ts";
import { search, type FieldMeta, type ModelMeta, type Row } from "./api.ts";
import { collect, EXPORT_CAP } from "./bulk.ts";
import type { App } from "./Chrome.tsx";
import { ControlPanel, type ViewDef, type PageAction } from "./ControlPanel.tsx";
import { useData, useRows } from "./data.tsx";
import { loadFavorites, readPref, writePref, type Favorite } from "./favorites.ts";
import { defaultFilter } from "./filters.ts";
import { exportColumns, loadCurrencySources, recordsCsv } from "./exportCsv.ts";
import { recordExtensionOf } from "./extensions.ts";
import { download, isEmpty, visibleFields } from "./format.ts";
import { MissedPage } from "./MissedPage.tsx";
import { NeededFirst, neededFirst } from "./neededFirst.tsx";
import type { CopySource } from "./linesCopy.ts";
import { ImportDialog } from "./ImportDialog.tsx";
import { ModelActions } from "./ModelActions.tsx";
import { actionTitle, fieldTitle, fieldTitleByName, modelTitle } from "./labels.ts";
import { PHONE_QUERY, useMedia } from "./media.ts";
import { pluralTitle } from "./plural.ts";
import { defaultView, newDefaults } from "./presentation.ts";
import { serverMessage } from "./serverMessage.ts";
import {
  applyFacets,
  decodeState,
  encodeState,
  groupable,
  sortRows,
  type Cond,
  type ViewState,
} from "./query.ts";
import { RecordPanel, useMissingRecord } from "./RecordPanel.tsx";
import { today } from "./quickFilters.ts";
import { prefersFullPage } from "./recordLayout.ts";
import { indexModels } from "./presentation.ts";
import { isFull, type Go, type Route } from "./route.ts";
import { isWithheldError, onServer, toServer } from "./serverQuery.ts";
import { EmptyState, Skeleton } from "./ui.tsx";
import { useAskAgainAfterClose, useRecord, useServerRows } from "./useServer.ts";
import { dateFields } from "./views/CalendarView.tsx";
import { hasGallery } from "./views/GalleryView.tsx";
import { kanbanField } from "./views/KanbanView.tsx";
import { listOrder } from "./views/listLayout.ts";
import { VIEW_REGISTRY, viewOf } from "./views/registry.ts";
import type { ViewProps } from "./views/types.ts";
import { canMove, governedNames, moveRecord, questionOf } from "./workflow.ts";

/** What a page that wraps ModelPage (a registration of extensions.ts) may do with it. */
export type ModelPageApi = {
  /** Open the new record form with some fields filled in. */
  openNew: (defaults?: Record<string, unknown>) => void;
};

type Props = {
  app: App;
  model: ModelMeta;
  route: Route;
  go: Go;
  /** Extra controls next to the search box (an app adds its own button). */
  extra?: ReactNode;
  /** Buttons in the top row, beside Import and New (Documents: Upload). */
  actions?: PageAction[];
  /** Replaces the generic "New" form, for a record an app creates with its own guided flow. */
  onNew?: () => void;
  /**
   * Asked each time the page opens on a new record (`id=new`, also through `openNew`): the values
   * the form starts with (a file picked on another page, the person's own employee record), under
   * any value `openNew` was given (a day picked in the calendar). `null`: none.
   */
  takeNewDefaults?: () => Record<string, unknown> | null;
  /** Drawn after the page and its dialogs: an app's own dialog, which may open the new form. */
  after?: (page: ModelPageApi) => ReactNode;
  /**
   * What the page shows when the search finds nothing, instead of the generic "No matches" (an
   * empty review queue is good news). `null`: the generic one. Not asked while text is typed.
   */
  noMatch?: (state: ViewState) => ReactNode | null;
  /**
   * The first step of a model with no record at all, in place of "Create the first one": a sentence
   * and its main button; creating by hand and importing stay beside it (Stock receives goods).
   */
  firstStep?: { hint: string; label: string; onClick: () => void };
  /** The address names a model the app does not have; said above the list. */
  missed?: boolean;
  /** Said when there is no record at all, in place of how to add one: they come from elsewhere. */
  emptyHint?: string;
};

const VIEWS: Record<string, ViewDef> = Object.fromEntries(
  Object.values(VIEW_REGISTRY).map((v) => [v.id, { id: v.id, label: v.label, icon: v.icon }]),
);

const PAGE_SIZES = [25, 50, 100, 200];

function storedView(model: string): string {
  try {
    return localStorage.getItem(`obop-view-${model}`) ?? "";
  } catch {
    return "";
  }
}

/** The views of a span of days: a filter on what is still to come would leave past days empty. */
const showsPastDays = (view: string) => view === "calendar" || view === "grid";

/** The signed-in user name (App keeps it in the session), for "Mine" and `$user` defaults. */
function signedInUser(): string {
  try {
    return sessionStorage.getItem("obop-user") ?? "";
  } catch {
    return "";
  }
}

/** A single-value `is` facet on a ref: the parent a list of children is opened from. */
function parentFacet(facets: Cond[], fields: FieldMeta[]) {
  if (facets.length !== 1) return undefined;
  const c = facets[0]!;
  if (c.op !== "is" || c.v.length !== 1 || !c.v[0]) return undefined;
  const f = fields.find((x) => x.name === c.f);
  return f?.kind === "ref" && f.to ? { field: f, id: c.v[0] } : undefined;
}

export function ModelPage({
  app,
  model,
  route,
  go,
  extra: appExtra,
  actions,
  onNew,
  takeNewDefaults,
  after,
  noMatch,
  firstStep,
  emptyHint,
  missed,
}: Props) {
  const d = useData();
  const title = modelTitle(model, app.module.id);
  const plural = pluralTitle(model, title);
  // What one new record is called, where the menu's name is no word for it (U201).
  const noun = recordExtensionOf(model.name).noun?.(null) ?? title;
  const user = useMemo(signedInUser, []);
  const phone = useMedia(PHONE_QUERY);
  const state = useMemo(() => decodeState(route.st), [route.st]);
  // The search text as it is typed (ControlPanel, 250 ms after the last key), before it becomes a
  // chip: it narrows the records at once, and is not part of the address.
  const [live, setLive] = useState("");
  const liveCond = useMemo<Cond | null>(() => (live ? { op: "search", v: live } : null), [live]);
  const query = useMemo<ViewState>(
    () => (liveCond ? { ...state, facets: [...state.facets, liveCond] } : state),
    [state, liveCond],
  );
  // The dialogs a view opens (bulk edit and delete) share one slot, which the list view rewrites
  // whenever it mounts. The import dialog is the page's own, so it has a slot of its own: the first
  // import into an empty model turns the empty state into the list, and that mount must not close it.
  const [extraDialog, setExtraDialog] = useState<ReactNode>(null);
  const [importing, setImporting] = useState(false);
  const [pageSize, setPageSizeState] = useState(() => {
    const n = readPref<number>("obop-pagesize", 100);
    return PAGE_SIZES.includes(n) ? n : 100;
  });

  // Fields withheld from this principal never come back, so they are left out of every view.
  // They are learned from whichever answer arrives: a search page or the full load.
  const [serverDenied, setServerDenied] = useState<string[]>([]);
  const [cachedDenied, setCachedDenied] = useState<string[]>([]);
  const denied = useMemo(
    () => [...new Set([...serverDenied, ...cachedDenied])],
    [serverDenied, cachedDenied],
  );
  const fields = useMemo(
    () => visibleFields(model.fields).filter((f) => !denied.includes(`${model.name}.${f.name}`)),
    [model, denied],
  );
  // Nobody can read a secret field, so the bar and the record do not name one as withheld (U020).
  const named = useMemo(() => {
    const secret = new Set(
      model.fields.filter((f) => f.class === "secret").map((f) => `${model.name}.${f.name}`),
    );
    return denied.filter((w) => !secret.has(w));
  }, [model, denied]);

  const available = useMemo(() => {
    const ids = ["list"];
    const canGroup = groupable(fields).length > 0;
    if (canGroup) ids.push("kanban");
    // Cards with the record's picture (Products, Contacts, Listings), or a package that asks for them.
    if (hasGallery(fields) || model.ui?.default_view === "gallery") ids.push("gallery");
    if (dateFields(fields).length) ids.push("calendar");
    if (canGroup) ids.push("pivot", "graph");
    // The week grid of a ref, a day and minutes (views/GridView.tsx), where the package asks for it.
    if (model.ui?.default_view === "grid") ids.push("grid");
    return ids;
  }, [fields, model]);
  const preferred = route.view || storedView(model.name);
  const view = available.includes(preferred) ? preferred : defaultView(model, available);

  // The list pages on the server (D49) whenever the server can answer the whole search. Kanban,
  // pivot, graph and calendar ask the server for counts, sums and pages (D4, `aggregate`) whenever
  // the filter is expressible. Anything else (an any-field search, a "contains" on a select, grouping
  // the list, a sort by a ref) loads the records, up to 5,000, and works in the browser. See
  // serverQuery.ts.
  // Without a sort of the person's own, the list starts in the model's default order (L2.4).
  const listDefault = useMemo(() => listOrder(model, fields), [model, fields]);
  // Sign keeps the transition field intact so a fresh link can always be issued.
  // Search and group by the derived value, including links revoked before the upgrade.
  const linkStatus =
    model.name === "sign_request" && model.fields.some((f) => f.name === "request_status");
  // i18n-memo-ok: a range bound is read the same in every language and region (a dot or a comma is
  // taken as the decimal mark); the only reader of the i18n store is fmt.exponent(), the digits of
  // the instance currency, which a change of language or region does not change
  const plan = useMemo(() => {
    const result = toServer(query, fields, listDefault);
    if (!linkStatus) return result;
    return {
      ...result,
      filter: result.filter.map((f) =>
        f.field === "state" ? { ...f, field: "request_status" } : f,
      ),
    };
  }, [query, fields, listDefault, linkStatus]);
  // The search's order: the person's sort, else the list's default (listLayout.ts `listOrder`).
  const order = plan.order;
  const grouped = query.group.length > 0;
  const serverMode = view === "list" && onServer(plan, query);
  const aggMode = view !== "list" && plan.rest.length === 0;
  const page = Math.max(1, parseInt(route.page, 10) || 1);
  const offset = (page - 1) * pageSize;

  const store = useRows(model.name, !serverMode && !aggMode);
  // In aggregate mode this asks for one record: it answers how many records match and which
  // fields are withheld; the view asks for the rest.
  const srv = useServerRows({
    enabled: serverMode || aggMode,
    model: model.name,
    filter: plan.filter,
    order: aggMode ? [] : order,
    offset: aggMode ? 0 : offset,
    limit: aggMode ? 1 : pageSize,
    // Only an order by text follows the language (the server collates it in the locale).
    collated:
      !aggMode &&
      order.some((o) => {
        const k = fields.find((f) => f.name === o.field)?.kind;
        return k === "text" || k === "longtext" || k === "select" || k === "ref";
      }),
  });
  useEffect(() => {
    if (srv.denied.length || serverDenied.length) setServerDenied(srv.denied);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [srv.denied]);
  useEffect(() => {
    if (store.denied.length || cachedDenied.length) setCachedDenied([...store.denied]);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [store.denied]);

  const base = useMemo(() => ({ app: route.app, model: route.model }), [route.app, route.model]);
  // The search in the address was set on this page (the person's own, also an empty one).
  const chose = useRef(false);
  const put = useCallback(
    (
      patch: {
        view?: string;
        id?: string;
        st?: string;
        page?: string;
        full?: string;
        field?: string;
      },
      replace = false,
      stays = false,
    ) => {
      const id = patch.id ?? route.id;
      if (patch.st !== undefined) chose.current = true;
      go(
        {
          ...base,
          ...(model.ui?.default_view === "grid"
            ? { month: route.month, week: route.week, tab: route.tab }
            : {}),
          ...(patch.field ? { field: patch.field } : {}),
          view: patch.view ?? route.view,
          id,
          st: patch.st ?? route.st,
          page: patch.page ?? route.page,
          // The record as a page (`&full=1`) stays while a record is open, also while the view or
          // the search changes; closing it goes back to the list.
          full: patch.full ?? (id ? route.full : ""),
        },
        { replace, stays },
      );
    },
    [
      go,
      base,
      route.view,
      route.id,
      route.st,
      route.page,
      route.full,
      route.week,
      route.month,
      route.tab,
      model.ui?.default_view,
    ],
  );
  // A new search starts on the first page.
  const setState = useCallback((s: ViewState) => put({ st: encodeState(s), page: "" }), [put]);
  // What a view hands back carries the live text as a facet: it stays out of the address.
  const setViewState = useCallback(
    (s: ViewState) =>
      setState(liveCond ? { ...s, facets: s.facets.filter((c) => c !== liveCond) } : s),
    [setState, liveCond],
  );
  // Typing narrows from the first page on, as a new search does.
  const onLive = useCallback(
    (text: string) => {
      if (text === live) return;
      setLive(text);
      if (route.page && route.page !== "1") put({ page: "" }, true);
    },
    [live, put, route.page],
  );

  // The package's default filter (`ui.default_filter`) as the address writes it, or "".
  const presetState = () => {
    const preset = defaultFilter(model, fields, { user, today: today() });
    return preset ? encodeState({ ...decodeState(""), facets: preset }) : "";
  };
  // Whether view `v` leaves that filter out: a view of past days (calendar, week grid) does when
  // the filter is about days ("Coming up"), which would leave the past empty. A filter on anything
  // else ("Not refused") applies there as on the list.
  const leftOut = (v: string) =>
    showsPastDays(v) &&
    !!defaultFilter(model, fields, { user, today: today() })?.some(
      (c) => "f" in c && /^date(time)?$/.test(model.fields.find((f) => f.name === c.f)?.kind ?? ""),
    );
  const applyPreset = () => {
    const st = leftOut(view) ? "" : presetState();
    // The field a link names (`&field=`, Q19) stays, so the record it opens still focuses it.
    if (st) put({ st, field: route.field }, true);
  };

  // A favorite marked default applies when the model opens without any search of its own; else the
  // package's default filter (`ui.default_filter`), which the person removes like any other. It
  // applies again whenever the address loses its search from outside (the sidebar entry of the
  // model, a link), not when the person cleared the search on this page (`chose`). A calendar or a
  // week grid shows past days too, so a filter about days is left out there (`leftOut`).
  useEffect(() => {
    if (route.st) {
      chose.current = false;
      return;
    }
    if (chose.current) return;
    const fav = loadFavorites(model.name).find((f) => f.isDefault);
    if (fav) {
      put({ st: encodeState(fav.state), view: fav.view }, true);
      return;
    }
    applyPreset();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [route.st]);
  // Back from such a view, by the switcher or a link, the filter that was left out applies.
  useEffect(() => {
    if (!route.st && !chose.current) applyPreset();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [view]);

  const setView = (v: string) => {
    try {
      localStorage.setItem(`obop-view-${model.name}`, v);
    } catch {
      /* ignore */
    }
    // The package's filter, left as it was, does not follow into a view of past days.
    const untouched =
      leftOut(v) &&
      !!route.st &&
      route.st === presetState() &&
      !loadFavorites(model.name).some((f) => f.isDefault);
    put({ view: v, page: "", ...(untouched ? { st: "" } : {}) });
    // So that it comes back with the list.
    if (untouched) chose.current = false;
  };

  const displayRows = (items: Row[]) =>
    items.map((r) => (r.request_status === "revoked" ? { ...r, state: "revoked" } : r));
  const rows = useMemo(
    () => (linkStatus ? displayRows(store.rows) : store.rows),
    [linkStatus, store.rows],
  );
  const filtered = useMemo(
    () =>
      serverMode || aggMode
        ? []
        : sortRows(
            applyFacets(rows, query.facets, fields, d.lookup),
            query.sort,
            fields,
            d.lookup,
            listDefault,
          ),
    // lookup changes when ref labels load
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [
      serverMode,
      aggMode,
      rows,
      query.facets,
      query.sort,
      fields,
      listDefault,
      d.version,
      d.lang,
      d.locale,
    ],
  );
  const paging = view === "list" && !grouped;
  const shown: Row[] = aggMode
    ? []
    : serverMode
      ? linkStatus
        ? displayRows(srv.rows)
        : srv.rows
      : paging
        ? filtered.slice(offset, offset + pageSize)
        : filtered;
  const total = serverMode || aggMode ? srv.total : filtered.length;

  // Deleting the last record of a page leaves an empty page: go back to the last one.
  useEffect(() => {
    if (!paging || page === 1) return;
    const settled = serverMode ? srv.loaded && !srv.loading : store.loaded;
    if (settled && total > 0 && offset >= total)
      put({ page: String(Math.max(1, Math.ceil(total / pageSize))) }, true);
  }, [
    paging,
    page,
    serverMode,
    srv.loaded,
    srv.loading,
    store.loaded,
    total,
    offset,
    pageSize,
    put,
  ]);

  /**
   * The values a new record starts with (UI plan 2.9, B5): what the caller gives (a kanban column,
   * a calendar day, a quick-create title) over the single-value filters of the search (the parent
   * a list of lines was opened from), over the defaults of presentation.ts `newDefaults` (today,
   * the instance currency, `active`, the package's `default` hints).
   */
  // New from a historical grid belongs to that period. Explicit values still win.
  const gridDay =
    view === "grid" && model.name === "timesheets_entry"
      ? selectedPeriodDay(route, today())
      : undefined;
  const startValues = useCallback(
    (given: Record<string, unknown> = {}) =>
      newDefaults(model, {
        facets: state.facets,
        route: gridDay ? { worked_on: gridDay, ...given } : given,
        user,
        instanceCurrency: getCurrency(),
      }),
    [model, state.facets, user, gridDay],
  );
  const [newValues, setNewValues] = useState<Record<string, unknown>>(() =>
    route.id === "new" ? startValues(takeNewDefaults?.() ?? {}) : {},
  );
  // The record a new one is a copy of (Duplicate): its lines are made with the copy.
  const [copyOf, setCopyOf] = useState<CopySource>();
  // `id=new` reached without openNew (the palette, a link): start from the search all the same.
  const openedHere = useRef(route.id === "new");
  useEffect(() => {
    if (route.id !== "new") {
      openedHere.current = false;
      return;
    }
    if (!openedHere.current) {
      setNewValues(startValues(takeNewDefaults?.() ?? {}));
      setCopyOf(undefined);
    }
    openedHere.current = true;
    // only when the route turns to a new record
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [route.id]);

  // A record with lines or many fields opens as a page (record form, plan 2.6).
  const asPage = useMemo(() => prefersFullPage(model, indexModels(d.modules)), [model, d.modules]);
  const open = (id: string) => put({ id, full: asPage ? "1" : "" });
  const close = useCallback(() => put({ id: "", full: "" }), [put]);
  const openNew = (given: Record<string, unknown> = {}, from?: CopySource) => {
    if (onNew) return onNew();
    openedHere.current = true;
    setCopyOf(from);
    setNewValues(startValues({ ...takeNewDefaults?.(), ...given }));
    put({ id: "new", full: asPage ? "1" : "" });
  };
  const found = useRecord(model.name, route.id, serverMode || aggMode ? srv.rows : store.rows);
  // Each turn to another record is another form, but one: the form of a new record goes on, with its
  // key, as the form of the record it made. So what is open over it stays, and what is under way in
  // it (a picker's new record, an upload) still reaches it.
  const form = useRef({ id: route.id, turn: 0, made: { id: "new", key: "" } }).current;
  if (form.id !== route.id) {
    form.id = route.id;
    form.turn++;
    if (form.made.id !== route.id) form.made = { id: "new", key: "" };
  }
  const newKey = `new-${form.turn}-${copyOf?.id}-${JSON.stringify(newValues)}`;
  const made = (id: string, here: boolean) => {
    if (here) form.made = { id, key: newKey };
    // A list in its default order shows the newest first: a new record is on the first page.
    const first = paging && !state.sort && listDefault[0]?.dir === "desc";
    // The new form's address is replaced by the record's: Back leaves it and does not open
    // an empty new form again (R16).
    put({ id, ...(first ? { page: "" } : {}) }, true, here);
  };
  // Until that record is read, its form goes on with what the save answered.
  const selected = route.id === "new" || (form.made.id === route.id && !found) ? "new" : found;
  useMissingRecord(found, route.id, () => put({ id: "", full: "" }, true));
  useAskAgainAfterClose(model.name, route.id);

  const governed = useMemo(() => governedNames(model), [model]);
  const update: ViewProps["update"] = async (id, patch) => {
    const body = { ...patch };
    for (const f of model.fields) if (f.computed || f.sequence) delete body[f.name];
    const r = await d.run(`${model.name}.update`, { id, ...body });
    if (r.kind === "ok") return null;
    if (r.kind === "approval") return sentText;
    return () => serverMessage(r.message);
  };
  const create: ViewProps["create"] = async (body) => {
    // A quick create (a kanban card) starts from the same values as the full form.
    const clean = startValues(body);
    // A governed field starts at its first option; the server refuses anything else.
    for (const g of governed) delete clean[g];
    // Computed values and numbers are the server's.
    for (const f of model.fields) if (f.computed || f.sequence) delete clean[f.name];
    const r = await d.run(`${model.name}.create`, clean);
    if (r.kind === "ok") {
      d.notify(t("{model} created", { model: title }));
      return null;
    }
    if (r.kind === "approval") return sentText;
    return () => serverMessage(r.message);
  };
  const moveState: ViewProps["moveState"] = async (id, field, to) => {
    const f = model.fields.find((x) => x.name === field);
    const row = (serverMode || aggMode ? srv.rows : rows).find((r) => r.id === id);
    if (!f || !row) return () => t("Record not found");
    // A list cell asks what the action's button asks (#102, #104); a cancel leaves the value.
    const step = canMove(model, f, row[field] as string | undefined, to, title, row).action;
    // A step that asks for something the row does not hold (why an entry is sent back) is taken
    // on the record, whose button asks for it, as a card of the board is (D95 `needs`).
    if (step?.ui?.needs?.some((n) => isEmpty(row[n]))) {
      open(id);
      return "unsaved";
    }
    const question = step && questionOf(model, step);
    if (question && !(await d.confirm(question, actionTitle(step), t("Cancel")))) return "unsaved";
    const out = await moveRecord(d.run, model, f, row, to, title);
    return out.kind === "ok" ? null : () => serverMessage(out.message);
  };
  const drill = (conds: Cond[]) =>
    put({
      view: "list",
      st: encodeState({ ...state, facets: [...state.facets, ...conds] }),
      page: "",
    });

  const applyFavorite = (f: Favorite) =>
    put({ st: encodeState(f.state), view: available.includes(f.view) ? f.view : view, page: "" });

  // The record's pager counts over the whole list (U206): past the loaded page it reads the one
  // record at that place and opens it with its page of the list.
  const openAt = async (index: number) => {
    let id = filtered[index]?.id;
    if (serverMode) {
      const q: Record<string, unknown> = { offset: index, limit: 1 };
      if (plan.filter.length) q.filter = plan.filter;
      if (order.length) q.order = order;
      const r = await search(d.token, model.name, q);
      if ("error" in r) return d.notify(serverMessage(r.error), "error");
      id = r.rows[0]?.id;
    }
    if (id) put({ id, page: String(Math.floor(index / pageSize) + 1) });
  };

  /** Every record the search matches, fetched page by page up to the cap (D1). */
  const fetchAll: ViewProps["fetchAll"] = async (o) => {
    if (!serverMode) {
      const rows = filtered.slice(0, o.cap);
      return {
        rows,
        total: filtered.length,
        truncated: filtered.length > rows.length,
        cancelled: false,
      };
    }
    return collect(
      async (offset, limit) => {
        const q: Record<string, unknown> = { offset, limit };
        if (plan.filter.length) q.filter = plan.filter;
        if (order.length) q.order = order;
        const r = await search(d.token, model.name, q);
        return "error" in r ? { error: r.error } : { rows: r.rows, total: r.total };
      },
      o.cap,
      o,
    );
  };

  /**
   * The phone's Export (its ⋯ menu): every record the search matches, with the list's columns.
   * In aggregate views the page holds no rows, so the records are fetched from the server.
   */
  const exportCsv = async () => {
    const got = !aggMode
      ? await fetchAll({ cap: EXPORT_CAP })
      : await collect(async (offset, limit) => {
          const q: Record<string, unknown> = { offset, limit, order };
          if (plan.filter.length) q.filter = plan.filter;
          const r = await search(d.token, model.name, q);
          return "error" in r ? { error: r.error } : { rows: r.rows, total: r.total };
        }, EXPORT_CAP);
    if ("error" in got) return d.notify(serverMessage(got.error), "error");
    const chosen = readPref<string[] | null>(`obop-list-cols:${model.name}`, null);
    const cols = exportColumns(model, fields, chosen);
    const modelOf = (m: string) => d.models.get(m)?.model;
    await loadCurrencySources(model, cols, modelOf, d.store);
    const csv = recordsCsv(model, cols, got.rows, {
      refText: d.refText,
      rowOf: (m, id) => d.store.cached(m)?.find((r) => r.id === id),
      modelOf,
      instanceCurrency: getCurrency(),
    });
    // Inside the phone host app no file was saved, and the app's notice has said so.
    if (!download(`${model.name}.csv`, csv)) return;
    d.notify(
      got.truncated
        ? t("Exported the first {count} of {total} records only", {
            count: fmt.integer(got.rows.length),
            total: fmt.integer(got.total),
          })
        : t("{count, plural, one {Exported # record} other {Exported # records}}", {
            count: got.rows.length,
          }),
    );
  };

  const vp: ViewProps = {
    model,
    title,
    heading: plural,
    user,
    fields,
    rows: shown,
    setDialog: setExtraDialog,
    // A calendar keeps the server's order unless the search sorts it. Without a sort a board takes
    // the model's default order itself, as the gallery does (KanbanView.tsx, GalleryView.tsx).
    server: aggMode ? { filter: plan.filter, order: query.sort ? plan.order : [] } : undefined,
    state: query,
    setState: setViewState,
    selectedId: route.id,
    onOpen: open,
    canCreate: model.can_create,
    canUpdate: model.can_update,
    canDelete: model.can_delete,
    update,
    create,
    moveState,
    newWith: openNew,
    drill,
    total,
    stale: serverMode && srv.stale,
    fetchAll,
    pager: paging
      ? {
          offset,
          limit: pageSize,
          busy: serverMode && srv.loading,
          setOffset: (o) => put({ page: String(Math.floor(o / pageSize) + 1) }),
          setLimit: (n) => {
            setPageSizeState(n);
            writePref("obop-pagesize", n);
            put({ page: "" });
          },
        }
      : undefined,
  };

  const View = viewOf(view).component;
  const kf = view === "kanban" ? kanbanField(fields, state.group[0], model) : undefined;
  const loaded = serverMode || aggMode ? srv.loaded : store.loaded;
  const error = serverMode || aggMode ? srv.error : store.error;
  const withheldError = !!error && isWithheldError(error);
  const truncated = !serverMode && !aggMode && store.loaded && store.total > rows.length;
  // A board with no record and no search has nothing to group (U097).
  const nothingToGroup = loaded && total === 0 && query.facets.length === 0;
  const canImport = !!model.can_bulk_create;
  const parent = parentFacet(state.facets, fields);
  const clearSearch = () => {
    setLive("");
    setState({ ...state, facets: [] });
  };

  /** What the page shows when nothing matches: the first record, a child's first, or no match. */
  const empty = (): ReactNode => {
    if (query.facets.length === 0) {
      const create = model.can_create
        ? {
            label: t("Create the first {model}", { model: inSentence(noun) }),
            onClick: () => openNew(),
          }
        : undefined;
      const importing = canImport
        ? { label: t("Import a CSV file"), onClick: () => setImporting(true) }
        : undefined;
      const usual = (
        <EmptyState
          icon="sparkle"
          title={t("No {model} yet", { model: inSentence(plural) })}
          hint={
            firstStep
              ? firstStep.hint
              : emptyHint
                ? emptyHint
                : model.access && !model.access.sees_all
                  ? t("You see only the records that are yours or shared with you.")
                  : model.can_create
                    ? canImport
                      ? t("Create the first one, or bring them in from a spreadsheet.")
                      : t("Create the first one to get started.")
                    : model.read_only
                      ? t("The app that owns these records has not published any yet.")
                      : t(
                          "Nobody has added one yet. You can see them here, but adding one needs another permission.",
                        )
          }
          action={firstStep ? { label: firstStep.label, onClick: firstStep.onClick } : create}
          secondary={firstStep ? create : importing}
          other={firstStep ? importing : undefined}
        />
      );
      const needed = neededFirst(model, app);
      return needed ? (
        <NeededFirst needed={needed} app={app} plural={plural}>
          {usual}
        </NeededFirst>
      ) : (
        usual
      );
    }
    if (parent && !liveCond) {
      const owner = d.refText(parent.field.to!, parent.id);
      return (
        <EmptyState
          icon="plus"
          title={t("No {model} on {parent} yet", { model: inSentence(plural), parent: owner })}
          hint={t("Add the first one here; it is linked to {parent}.", { parent: owner })}
          action={
            model.can_create
              ? {
                  label: t("Add {model}", { model: inSentence(noun) }),
                  onClick: () => openNew(),
                }
              : undefined
          }
          secondary={{
            label: t("Show all {model}", { model: inSentence(plural) }),
            onClick: clearSearch,
          }}
        />
      );
    }
    const own = live ? null : (noMatch?.(state) ?? null);
    if (own) return own;
    return (
      <EmptyState
        icon="search"
        title={t("No matches")}
        hint={
          live
            ? t("Nothing fits “{text}” with the current filters.", { text: live })
            : t("No record fits the current search.")
        }
        action={{ label: t("Clear filters"), onClick: clearSearch }}
      />
    );
  };

  return (
    <>
      <section className="main panel" aria-label={title}>
        {missed && <MissedPage />}
        <ControlPanel
          appName={app.name}
          title={title}
          heading={plural}
          model={model.name}
          meta={model}
          fields={fields}
          canCreate={model.can_create}
          onNew={() => openNew()}
          // A phone's list has New in its bottom bar. While it loads there is none either: the
          // floating button would show and then jump away from under a finger.
          newInFoot={view === "list" && !error && (!loaded || total > 0)}
          onImport={canImport ? () => setImporting(true) : undefined}
          onExport={() => void exportCsv()}
          state={state}
          setState={setState}
          lookup={d.lookup}
          views={available.map((v) => VIEWS[v]!)}
          view={view}
          setView={setView}
          applyFavorite={applyFavorite}
          count={total}
          onLive={onLive}
          user={user}
          actions={actions}
          extra={
            <>
              {kf && !phone && !nothingToGroup && (
                <label className="inline-field">
                  <span>{t("Group by")}</span>
                  <select
                    value={kf.name}
                    onChange={(e) => setState({ ...state, group: [e.target.value] })}
                  >
                    {groupable(fields).map((f) => (
                      <option key={f.name} value={f.name}>
                        {f.kind === "date"
                          ? t("{field} (month)", { field: fieldTitle(f) })
                          : fieldTitle(f)}
                      </option>
                    ))}
                  </select>
                </label>
              )}
              {appExtra}
              <ModelActions model={model} />
            </>
          }
        />
        {model.read_only && (
          <p className="notice-bar" role="note" data-testid="read-only-note">
            {t(
              "Read-only: these records are kept up to date by the app that owns them, so they cannot be created, changed or deleted here.",
            )}
          </p>
        )}
        {named.length > 0 && (
          <p className="notice-bar">
            {t("Withheld from you: {fields}", {
              fields: named
                .map((w) => fieldTitleByName(w.split(".")[1] ?? w, model.fields))
                .join(", "),
            })}
          </p>
        )}
        {truncated && (
          <p className="notice-bar" role="status">
            {t(
              "Showing the first {shown} of {total} records. Narrow the search, or use the list, which pages through all of them.",
              { shown: fmt.integer(rows.length), total: fmt.integer(store.total) },
            )}
          </p>
        )}
        <div className={`content view-${view}`}>
          {withheldError ? (
            <EmptyState
              title={t("This search uses a field you cannot read")}
              hint={serverMessage(error)}
              action={{
                label: t("Clear filters and sorting"),
                onClick: () => {
                  setLive("");
                  put({ st: "", page: "" });
                },
              }}
            />
          ) : error && !(aggMode && view === "grid") ? (
            // The time grid reads its period itself, and says so when that fails.
            <EmptyState title={t("Could not load records")} hint={serverMessage(error)} />
          ) : !loaded ? (
            <Skeleton rows={8} cols={Math.min(fields.length, 5)} />
          ) : total === 0 &&
            // The week grid is where the first entry is typed: it is drawn empty.
            view !== "grid" &&
            (view !== "calendar" || query.facets.length === 0) ? (
            empty()
          ) : (
            <View {...vp} />
          )}
        </div>
      </section>
      {extraDialog}
      {after?.({ openNew })}
      {importing && (
        <ImportDialog model={model} title={title} onClose={() => setImporting(false)} />
      )}
      {selected && (
        <RecordPanel
          key={route.id === "new" ? newKey : form.made.key || route.id}
          model={model}
          fields={fields}
          row={selected === "new" ? null : selected}
          defaults={newValues}
          withheld={named}
          title={title}
          onClose={close}
          siblings={shown.map((r) => r.id)}
          position={paging ? { offset, total, openAt: (i) => void openAt(i) } : undefined}
          onOpen={(id) => put({ id })}
          full={isFull(route)}
          onFull={(on) => put({ full: on ? "1" : "" }, true)}
          onDuplicate={(values, from) => openNew(values, from)}
          copyOf={route.id === "new" ? copyOf : undefined}
          onSaved={(id) => put({ id })}
          onMade={made}
        />
      )}
    </>
  );
}
