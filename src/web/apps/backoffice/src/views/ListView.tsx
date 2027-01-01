import {
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type MouseEvent,
  type ReactNode,
} from "react";
import { Badge as UiBadge, describeFor, fmt, getCurrency, getLang, inSentence, t } from "@obop/ui";
import { call, type Command, type FieldMeta, type ModelMeta, type Row } from "../api.ts";
import { ActionDialog } from "../ActionDialog.tsx";
import { BlobThumb } from "../BlobFields.tsx";
import { BulkDialog } from "../BulkDialog.tsx";
import { BULK_CAP, EXPORT_CAP, outcomeOf } from "../bulk.ts";
import { Cell } from "../fields.tsx";
import { useData } from "../data.tsx";
import { readPref, writePref } from "../favorites.ts";
import {
  companyDay,
  decimalText,
  download,
  formatDate,
  instantShort,
  instantText,
  isEmpty,
  isMasked,
  optionLabel,
  personName,
  plainText,
} from "../format.ts";
import { exportColumns, loadCurrencySources, recordsCsv } from "../exportCsv.ts";
import { actionTitle, fieldTitle, fieldTitleByName, modelTitle } from "../labels.ts";
import { PHONE_QUERY, useMedia } from "../media.ts";
import { shownNumber } from "../inputs/display.ts";
import {
  currencyOf,
  currencyUntold,
  decidesCurrency,
  displayOf,
  holdsLogin,
  listColumns,
  stateFieldOf,
  subtitleOf,
  templateFields,
  titleChoices,
  titleOf,
  toneClassOf,
  type PresentCtx,
} from "../presentation.ts";
import {
  buildGroups,
  describeCond,
  formatSumRows,
  sumByCurrency,
  type Group,
  type Sort,
} from "../query.ts";
import { quickLabel } from "../filters.ts";
import { useQuickFilters } from "../FilterPanel.tsx";
import { MoneySums } from "./MoneySums.tsx";
import { DeleteDialog } from "../DeleteDialog.tsx";
import { nounFor } from "../remove.ts";
import { serverMessage } from "../serverMessage.ts";
import { Button, Pager, Popover, Icon } from "../ui.tsx";
import { canMove, isGoverned, questionOf } from "../workflow.ts";
import { mainMoneyOf } from "./board.ts";
import { bulkActions, runnableOn, type BulkAction } from "./bulkActions.ts";
import { Due } from "./Due.tsx";
import { ListSheet } from "./ListSheet.tsx";
import { InlineEdit } from "./InlineEdit.tsx";
import {
  cardMeta,
  canSortBy,
  cardRoles,
  chooseColumns,
  dueLevel,
  editableField,
  firstColumnMode,
  isMaskedValue,
  listOrder,
  listSummable,
  nextSort,
  fitColumns,
  keptColumns,
  nameColumn,
  type CardRoles,
} from "./listLayout.ts";
import { calendarSpec, clockOf } from "./calendarModel.ts";
import type { ViewProps } from "./types.ts";

type Item = { t: "group"; g: Group } | { t: "row"; row: Row; ri: number };

function flatten(groups: Group[], collapsed: Set<string>, out: Item[], counter: { n: number }) {
  for (const g of groups) {
    out.push({ t: "group", g });
    if (collapsed.has(g.path)) continue;
    if (g.children.length) flatten(g.children, collapsed, out, counter);
    else for (const row of g.rows) out.push({ t: "row", row, ri: counter.n++ });
  }
}

const isNum = (f: FieldMeta) => f.kind === "number" || f.kind === "money" || f.kind === "decimal";

/** The selection column, in pixels (list.css .list .selcol). */
const SELECT_COL_PX = 52;

/** How long a click on an editable cell waits for a second click, which edits it in place. */
const DOUBLE_MS = 250;

/** A plain click on a link inside a row opens the row; Ctrl, Cmd or Shift leave it to the browser. */
function rowLinkClick(e: MouseEvent) {
  if (e.ctrlKey || e.metaKey || e.shiftKey) e.stopPropagation();
  else e.preventDefault();
}

/** What a tap or click on a record means: open it, or tick it while a phone is selecting. */
type Open = (row: Row) => void;

export function ListView(p: ViewProps) {
  const d = useData();
  const { fields, rows, state, setState } = p;
  const model = p.model;
  // A phone shows one card per record (list.css); a device without hover never waits for a
  // second tap, so a tap opens the record at once.
  const phone = useMedia(PHONE_QUERY);
  const touch = useMedia("(hover: none)");

  // The width the table has decides how many columns it shows (presentation.ts listColumns).
  const root = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(1200);
  useLayoutEffect(() => {
    const el = root.current;
    if (!el) return;
    const measure = () => {
      // The box of the table without its scroll bar. jsdom measures nothing; 16 px steps (down, so
      // the columns never overflow) keep a resize from redrawing the table at every pixel.
      const w = Math.floor(el.clientWidth / 16) * 16;
      if (w > 0) setWidth((old) => (old === w ? old : w));
    };
    measure();
    if (typeof ResizeObserver !== "function") return;
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  // Columns the person picked themselves; null keeps the ranking of presentation.ts.
  const prefKey = `obop-list-cols:${model.name}`;
  const [custom, setCustom] = useState<string[] | null>(() =>
    readPref<string[] | null>(prefKey, null),
  );
  // Every column has a width by its kind and head (listLayout.ts columnWidth) and the table is laid
  // out fixed, so the columns that fit are known before anything is drawn: low-ranked ones go
  // until the rest fit, never the title, the first amount or the status. Columns the person picked
  // all stay; the table then scrolls sideways inside its box.
  const stateName = stateFieldOf(model)?.name;
  const { cols, widths, noRoom, named } = useMemo(() => {
    const ranked = chooseColumns(model, fields, 100_000, rows, custom);
    const named = nameColumn(model, ranked);
    const fit = fitColumns(
      ranked,
      custom ? Infinity : width,
      fieldTitle,
      stateName,
      keptColumns(model, ranked),
      named,
    );
    // What there is no room for (U207); never a column the person chose, as those all stay.
    return { ...fit, named, noRoom: ranked.filter((f) => !fit.cols.includes(f)) };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [model, fields, width, rows, custom, stateName, d.lang]);
  const mode = firstColumnMode(model, cols);
  const roles = useMemo(() => cardRoles(model, fields, rows), [model, fields, rows]);
  // The start time that goes with the day of a record ("12 Dec 2026, 09:30").
  const when = useMemo(() => calendarSpec(model, fields), [model, fields]);
  const clockFor = (r: Row, f: FieldMeta) => {
    const v = when?.startMinute && f.name === when.start.name ? r[when.startMinute.name] : null;
    return typeof v === "number" ? clockOf(v) : "";
  };
  // A package line under the title that names two records ("Shelf A1 → Shop floor") says more on a
  // card than the first of them does. Two records in two alternatives of the line do not.
  const twoRecordLine = useMemo(
    () =>
      (model.ui?.subtitle ?? "")
        .split("|")
        .some(
          (alt) =>
            new Set(
              templateFields(alt).filter(
                (n) => model.fields.find((f) => f.name === n)?.kind === "ref",
              ),
            ).size > 1,
        ),
    [model],
  );
  const order = useMemo(() => listOrder(model, fields), [model, fields]);
  // Withheld from this person (the page leaves them out of `fields`): shown greyed among the columns.
  const withheld = useMemo(
    () =>
      model.fields.filter((f) => f.class !== "secret" && !fields.some((x) => x.name === f.name)),
    [model, fields],
  );

  const ctx = useMemo<PresentCtx>(
    () => ({
      refText: d.refText,
      rowOf: (m, id) => d.store.peek(m)?.find((r) => r.id === id),
      modelOf: (m) => d.models.get(m)?.model,
      moduleId: d.models.get(model.name)?.module.id,
      instanceCurrency: getCurrency(),
    }),
    [d, model.name],
  );
  const currencyFor = (row: Row) => currencyOf(row, model, ctx);
  const today = companyDay();

  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [collapsed, setCollapsed] = useState<Set<string>>(new Set());
  const [editing, setEditing] = useState<{ id: string; field: string } | null>(null);
  // "Edit in list": a click on a cell edits it in place instead of opening the record.
  const editKey = `obop-list-edit:${model.name}`;
  const [editMode, setEditModeState] = useState(() => readPref<boolean>(editKey, false));
  const setEditMode = (on: boolean) => {
    setEditModeState(on);
    writePref(editKey, on);
    if (!on) setEditing(null);
  };
  // A phone selects records only after "Select", as a phone's own lists do.
  const [selecting, setSelecting] = useState(false);
  const [pos, setPos] = useState({ r: 0, c: 1 });
  const [deleting, setDeleting] = useState(false);
  // "Select all N matching" (D1): the selection is the whole search, not only this page.
  const [allMatching, setAllMatching] = useState(false);
  const [bulk, setBulk] = useState<
    | { kind: "delete" }
    | { kind: "set"; field: FieldMeta; value: string | boolean }
    // An action (U109, U239): first its one question, then the run. `rows`: the ticked records
    // it fits; without them it runs on every matching record it fits. `of`: the search it was asked
    // about, which can have changed when the answer comes.
    | { kind: "ask"; action: Command; danger: boolean; rows?: Row[]; of: ViewProps }
    | {
        kind: "action";
        action: Command;
        rows?: Row[];
        of: ViewProps;
        values: Record<string, unknown>;
      }
    | null
  >(null);
  const [exporting, setExporting] = useState<{
    done: number;
    total: number;
    print: boolean;
  } | null>(null);
  const cancelExport = useRef(false);
  const grid = useRef<HTMLTableSectionElement>(null);
  const pending = useRef<number | undefined>(undefined);
  useEffect(() => () => window.clearTimeout(pending.current), []);

  const live = useMemo(() => {
    const ids = new Set(rows.map((r) => r.id));
    return new Set([...selected].filter((id) => ids.has(id)));
  }, [selected, rows]);
  useEffect(() => {
    if (live.size !== selected.size) setSelected(live);
  }, [live, selected]);

  const levels = state.group
    .map((g) => fields.find((f) => f.name === g))
    .filter((f): f is FieldMeta => !!f);
  const groups = useMemo(
    () => (levels.length ? buildGroups(rows, levels, d.lookup) : []),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [rows, state.group, d.lookup, d.lang, d.locale],
  );
  const items = useMemo(() => {
    if (!groups.length) return rows.map((row, ri): Item => ({ t: "row", row, ri }));
    const out: Item[] = [];
    flatten(groups, collapsed, out, { n: 0 });
    return out;
  }, [groups, rows, collapsed]);

  // A different search is a different set of records: the page selection and "all matching" end,
  // with any question asked about them.
  const searchKey = JSON.stringify(state.facets);
  useEffect(() => {
    setAllMatching(false);
    setSelected((s) => (s.size ? new Set() : s));
    setDeleting(false);
    setBulk(null);
  }, [searchKey, model.name]);
  const pageOn = rows.length > 0 && live.size === rows.length;
  const allOn = rows.length > 0 && (allMatching || pageOn);
  const selCount = allMatching ? p.total : live.size;
  const hasSelection = live.size > 0 || allMatching;
  // Not while `total` counts another search than the one a bulk action would collect.
  const offerAll = pageOn && !allMatching && !p.stale && p.total > rows.length;
  // Phone: the checkboxes show while selecting; elsewhere always.
  const showSelect = !phone || selecting || hasSelection;
  const sums = cols.map((f) => listSummable(f, model));
  const firstSum = sums.indexOf(true);
  const phoneSum = roles.money && listSummable(roles.money, model) ? roles.money : undefined;
  // The column whose total says how much of it was refunded or cancelled (U014).
  const mainSum = phone ? phoneSum : mainMoneyOf(model, cols);
  const nCols = (phone ? 1 : cols.length) + 1;

  // The list's order: the person's sort, else the default order (marked, not chosen).
  // A saved or linked sort on a picture or a file is not a sort (#89): the default order shows.
  const ownSort =
    state.sort && fields.some((f) => f.name === state.sort!.f && !canSortBy(f))
      ? undefined
      : state.sort;
  const shownSort: (Sort & { chosen: boolean }) | undefined = ownSort
    ? { ...ownSort, chosen: true }
    : order[0] && order[0].field !== "id"
      ? { f: order[0].field, dir: order[0].dir, chosen: false }
      : undefined;
  const sortBy = (f: FieldMeta) =>
    setState({ ...state, sort: nextSort(state.sort, f.name, order) });

  const setColumns = (names: string[]) => {
    setCustom(names);
    writePref(prefKey, names);
    setEditing(null);
  };
  const resetColumns = () => {
    setCustom(null);
    writePref(prefKey, null);
  };
  const toggleColumn = (f: FieldMeta, on: boolean) => {
    const names = cols.map((c) => c.name);
    if (!on) return setColumns(names.filter((n) => n !== f.name));
    // A new column goes before the status, which stays last.
    const last = cols.at(-1);
    const keepLast = last && last.kind === "select" && last.name === roles.state?.name;
    setColumns(keepLast ? [...names.slice(0, -1), f.name, last.name] : [...names, f.name]);
  };

  const toggle = (id: string) => {
    if (allMatching) {
      // Unticking one record leaves "all matching": what is on this page stays selected.
      setAllMatching(false);
      setSelected(new Set(rows.map((r) => r.id).filter((x) => x !== id)));
      return;
    }
    setSelected((s) => {
      const n = new Set(s);
      if (n.has(id)) n.delete(id);
      else n.add(id);
      return n;
    });
  };
  const clearSelection = () => {
    setSelected(new Set());
    setAllMatching(false);
  };

  function cellText(f: FieldMeta, r: Row) {
    return plainText(f, r[f.name], d.refText, f.kind === "money" ? currencyFor(r) : undefined);
  }
  /** A value as a person reads it on a card: minutes as "1 h 30", metres as km, 1,250 grouped. */
  function readText(f: FieldMeta, r: Row) {
    const v = r[f.name];
    if ((f.kind !== "number" && f.kind !== "decimal") || isEmpty(v) || isMasked(v))
      return cellText(f, r);
    return (
      shownNumber(displayOf(f), v) ?? (f.kind === "number" ? fmt.integer(v) : decimalText(v, f))
    );
  }
  /** A value as a phone card's second line reads it: dates in the region's words, refs by name. */
  function shortText(f: FieldMeta, r: Row): string {
    const v = r[f.name];
    if (isEmpty(v)) return "";
    if (f.kind === "ref" && f.to) return d.refText(f.to, String(v));
    if (f.kind === "date") return formatDate(v);
    if (f.kind === "datetime") return instantShort(v)?.text ?? instantText(v);
    if (f.kind === "money") return fmt.money(v, currencyFor(r));
    if (f.kind === "select") return optionLabel(String(v), f);
    if (holdsLogin(f)) return personName(String(v));
    return readText(f, r);
  }
  /**
   * The records an export or a print takes, with the list's columns: the ticked rows of this
   * page, else everything the search matches, fetched page by page. `null`: not this time.
   */
  async function gather(print: boolean) {
    let pick = allMatching ? [] : rows.filter((r) => live.has(r.id));
    if (allMatching || !pick.length) {
      cancelExport.current = false;
      setExporting({ done: 0, total: p.total, print });
      const got = await p.fetchAll({
        cap: EXPORT_CAP,
        cancelled: () => cancelExport.current,
        onProgress: (done, total) => setExporting({ done, total, print }),
      });
      setExporting(null);
      if ("error" in got) {
        d.notify(serverMessage(got.error), "error");
        return null;
      }
      if (got.cancelled) {
        d.notify(print ? t("Printing cancelled") : t("Export cancelled"), "info");
        return null;
      }
      pick = got.rows;
      if (got.truncated) {
        const count = fmt.integer(pick.length);
        const total = fmt.integer(got.total);
        d.notify(
          print
            ? t("Printing the first {count} of {total} records only", { count, total })
            : t("Exported the first {count} of {total} records only", { count, total }),
          "info",
        );
      }
    }
    // Never only the columns the window has room for (or none, on a phone, which shows cards).
    const out = exportColumns(model, fields, custom);
    await loadCurrencySources(model, out, (m) => d.models.get(m)?.model, d.store);
    return { rows: pick, cols: out };
  }

  async function exportCsv() {
    const got = await gather(false);
    if (!got) return;
    // Inside the phone host app no file was saved, and the app's notice has said so.
    if (!download(`${model.name}.csv`, recordsCsv(model, got.cols, got.rows, ctx))) return;
    d.notify(
      t("{count, plural, one {Exported # record} other {Exported # records}}", {
        count: got.rows.length,
      }),
    );
  }

  // What is on the print sheet while the browser prints (U176). Its head says the page's heading
  // and the search in the words of the chips on screen ("Not erased", not the condition).
  const quick = useQuickFilters(model, fields, p.user);
  const [printing, setPrinting] = useState<{ rows: Row[]; cols: FieldMeta[] } | null>(null);
  async function printList() {
    const got = await gather(true);
    if (got) setPrinting(got);
  }
  useEffect(() => {
    if (!printing) return;
    const done = () => setPrinting(null);
    window.addEventListener("afterprint", done);
    window.print();
    return () => window.removeEventListener("afterprint", done);
  }, [printing]);
  /** A value as it prints: as a card reads it, an amount in the currency of its own record. */
  const printText = (f: FieldMeta, r: Row) => {
    if (f.kind !== "money" || isEmpty(r[f.name]) || isMasked(r[f.name])) return shortText(f, r);
    if (currencyUntold(r, model, ctx, f)) return "";
    return fmt.money(r[f.name] as number, currencyOf(r, model, ctx, f) ?? getCurrency());
  };
  const printSheet = printing && (
    <ListSheet
      title={p.heading ?? p.title}
      search={state.facets
        .map((c) => quickLabel(c, quick) ?? describeCond(c, fields, d.lookup))
        .join(", ")}
      heads={printing.cols.map((f) => ({ text: fieldTitle(f), num: isNum(f) }))}
      rows={printing.rows.map((r) => ({
        id: r.id,
        cells: printing.cols.map((f, i) => ({
          text:
            i === 0 && firstColumnMode(model, printing.cols) === "title"
              ? titleOf(model, r, ctx)
              : printText(f, r),
          num: isNum(f),
        })),
      }))}
    />
  );
  async function bulkSet(f: FieldMeta, value: string | boolean) {
    if (allMatching) return setBulk({ kind: "set", field: f, value });
    const ids = [...live];
    const results = await Promise.all(ids.map((id) => p.update(id, { [f.name]: value })));
    const failed = results.filter(Boolean);
    d.notify(
      failed.length
        ? t("{ok} updated, {failed} failed: {reason}", {
            ok: ids.length - failed.length,
            failed: failed.length,
            reason: failed[0]?.() ?? "",
          })
        : t("{count, plural, one {Set {field} on # record} other {Set {field} on # records}}", {
            count: ids.length,
            field: fieldTitle(f),
          }),
      failed.length ? "error" : "ok",
    );
  }

  // What the list does not change in place opens the record: a currency or a journal (the amounts
  // of the record would change their meaning unread), and an amount whose currency is not known here.
  const canEditCell = (row: Row, f: FieldMeta) =>
    !phone &&
    p.canUpdate &&
    editableField(f) &&
    !isMaskedValue(row[f.name]) &&
    !decidesCurrency(model, f) &&
    !(f.kind === "money" && currencyUntold(row, model, ctx, f));
  // The editable cells of a row in column order, for Tab and Shift+Tab while editing.
  const editableCols = (row: Row) => cols.filter((f, i) => i > 0 && canEditCell(row, f));

  const focusCell = (r: number, c: number) => {
    const el = grid.current?.querySelector<HTMLElement>(`td[data-r="${r}"][data-c="${c}"]`);
    el?.focus();
  };
  // A cell that is not drawn any more (its row left the list, its group was closed, the window became
  // a phone's) is not edited any more, whatever becomes of its save: it must not open again, with an
  // old value, when it comes back. The keys go on from its place, unless the person is elsewhere.
  const editGone =
    !!editing &&
    (phone ||
      !cols.some((f) => f.name === editing.field) ||
      !items.some((i) => i.t === "row" && i.row.id === editing.id));
  useEffect(() => {
    if (!editGone) return;
    setEditing(null);
    if (!document.activeElement || document.activeElement === document.body)
      // Only the rows of open groups are drawn, and counted.
      focusCell(
        Math.min(pos.r, items.filter((i) => i.t === "row").length - 1),
        Math.min(pos.c, nCols - 1),
      );
    // Once, when the cell goes: from where it was then.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [editGone]);
  const onGridKey = (e: KeyboardEvent<HTMLTableSectionElement>) => {
    const td = (e.target as HTMLElement).closest<HTMLElement>("td[data-r]");
    if (!td || e.target !== td || editing) return;
    const r = Number(td.dataset.r);
    const c = Number(td.dataset.c);
    const last = rows.length - 1;
    const move = (nr: number, nc: number) => {
      e.preventDefault();
      focusCell(Math.max(0, Math.min(last, nr)), Math.max(0, Math.min(nCols - 1, nc)));
    };
    const row = items.find((i): i is Extract<Item, { t: "row" }> => i.t === "row" && i.ri === r);
    if (e.key === "ArrowDown") move(r + 1, c);
    else if (e.key === "ArrowUp") move(r - 1, c);
    else if (e.key === "ArrowRight") move(r, c + 1);
    else if (e.key === "ArrowLeft") move(r, c - 1);
    else if (e.key === "Home") move(e.ctrlKey ? 0 : r, 0);
    else if (e.key === "End") move(e.ctrlKey ? last : r, nCols - 1);
    else if (e.key === "Enter" && row) {
      e.preventDefault();
      p.onOpen(row.row.id);
    } else if (e.key === " " && row) {
      e.preventDefault();
      toggle(row.row.id);
    } else if (e.key === "F2" && row && !phone && c >= 1 && c <= cols.length) {
      e.preventDefault();
      const f = cols[c - 1]!;
      if (canEditCell(row.row, f)) setEditing({ id: row.row.id, field: f.name });
    }
  };

  const recordHref = (row: Row) => d.linkTo(model.name, { id: row.id });
  const openInTab = (row: Row) => {
    const href = recordHref(row);
    if (href) window.open(href, "_blank", "noopener");
  };
  // Where the mouse went down: a click that ends elsewhere with text selected was a drag to
  // select that text (to copy it), not a click on the record.
  const down = useRef<{ x: number; y: number } | null>(null);
  const draggedToSelect = (e: MouseEvent) => {
    const d0 = down.current;
    if (!d0 || Math.hypot(e.clientX - d0.x, e.clientY - d0.y) < 5) return false;
    const s = window.getSelection();
    return !!s && !s.isCollapsed;
  };
  const open: Open = (row) => (phone && selecting ? toggle(row.id) : p.onOpen(row.id));

  /**
   * A click anywhere in a row opens the record. "Edit in list" turns a click on an editable cell
   * into editing it; without it a double-click (or F2) does, so a click on such a cell waits a moment
   * for the second one. The first column always opens the record, at once.
   */
  function clickCell(e: MouseEvent<HTMLElement>, row: Row, f: FieldMeta, ci: number) {
    window.clearTimeout(pending.current);
    // The cell, not the words in it, holds the focus: the arrow keys go on from there, and closing
    // the record comes back to it.
    e.currentTarget.focus({ preventScroll: true });
    const editable = ci > 0 && canEditCell(row, f);
    const edit = () => {
      // A double-click also selected the word under the mouse; the input takes over from it.
      window.getSelection()?.removeAllRanges();
      setEditing({ id: row.id, field: f.name });
    };
    if (editable && e.detail >= 2 && !editMode) return edit();
    if (draggedToSelect(e)) return;
    if (e.ctrlKey || e.metaKey || e.shiftKey) return openInTab(row);
    if (editable && editMode) return edit();
    const tap = (e.nativeEvent as PointerEvent).pointerType === "touch" || touch;
    if (!editable || tap) return open(row);
    pending.current = window.setTimeout(() => open(row), DOUBLE_MS);
  }
  const auxCell = (e: MouseEvent, row: Row) => {
    if (e.button === 1) openInTab(row);
  };

  // A governed field moves through its actions, so it is not set in bulk; a computed, numbered or
  // read-only one is not set at all.
  const settableFields = fields.filter(
    (f) => (f.kind === "select" || f.kind === "bool") && editableField(f) && !isGoverned(model, f),
  );
  const selectedRecords = rows
    .filter((r) => live.has(r.id))
    .map((r) => ({ id: r.id, label: titleOf(model, r, ctx) }));

  // The actions of the ticked records; with all matching selected, those of this page.
  const offered = bulkActions(
    model,
    rows.filter((r) => allMatching || live.has(r.id)),
  );
  const actionButton = (a: BulkAction) =>
    allMatching
      ? actionTitle(a.action)
      : t("{action} {count}", {
          action: actionTitle(a.action),
          count: fmt.integer(a.rows.length),
        });
  const askAction = (a: BulkAction) =>
    setBulk({
      kind: "ask",
      action: a.action,
      danger: a.danger,
      of: p,
      ...(!allMatching && { rows: a.rows }),
    });

  const closeBulk = () => {
    setBulk(null);
    p.setDialog(null);
  };
  function actionQuestion(a: Command, ticked?: Row[]): string {
    const own = questionOf(model, a);
    const action = actionTitle(a);
    const counted = ticked
      ? t("{count, plural, one {{action} # record?} other {{action} # records?}}", {
          action,
          count: ticked.length,
        })
      : t("{action} on every record of this search that allows it?", { action });
    return own ? `${counted} ${own}` : counted;
  }
  /** One record of an action's run; `rows` are collected for it, so it fits each. */
  const runAction = async (row: Row, a: Command, values: Record<string, unknown>) =>
    outcomeOf(
      { id: row.id, label: titleOf(model, row, ctx) },
      await call(d.token, a.id, { id: row.id, ...values }),
    );

  // The dialog lives in the model page: a bulk delete can empty the list, which replaces this view
  // while the dialog still has its results to show.
  const bulkDialog = !bulk ? null : bulk.kind === "ask" ? (
    <ActionDialog
      action={bulk.action}
      label={
        bulk.rows
          ? actionButton({ action: bulk.action, rows: bulk.rows, danger: bulk.danger })
          : actionTitle(bulk.action)
      }
      needs={(bulk.action.ui?.needs ?? []).flatMap((n) => fields.find((f) => f.name === n) ?? [])}
      question={actionQuestion(bulk.action, bulk.rows)}
      danger={bulk.danger}
      currency={getCurrency()}
      onCancel={closeBulk}
      onConfirm={(values) =>
        setBulk({ kind: "action", action: bulk.action, rows: bulk.rows, of: bulk.of, values })
      }
    />
  ) : bulk.kind === "action" ? (
    <BulkDialog
      confirmed
      title={actionTitle(bulk.action)}
      total={bulk.rows?.length ?? bulk.of.total}
      question={() => actionQuestion(bulk.action, bulk.rows)}
      confirmLabel={() => actionTitle(bulk.action)}
      collect={async (o) => {
        if (bulk.rows)
          return { rows: bulk.rows, total: bulk.rows.length, truncated: false, cancelled: false };
        const got = await bulk.of.fetchAll(o);
        if ("error" in got) return got;
        const fits = (r: Row) => runnableOn(model, r).some((a) => a.id === bulk.action.id);
        return { ...got, rows: got.rows.filter(fits) };
      }}
      labelOf={(row) => titleOf(model, row, ctx)}
      noun={(n) => nounFor(inSentence(p.title), n)}
      apply={(row) => runAction(row, bulk.action, bulk.values)}
      onClose={closeBulk}
      onDone={(results) => {
        // What was not done stays ticked: the refused, and those the action did not fit.
        const done = new Set(results.filter((r) => r.status !== "failed").map((r) => r.id));
        setAllMatching(false);
        setSelected((s) => new Set([...s].filter((id) => !done.has(id))));
        void d.changed(model.name);
      }}
    />
  ) : (
    <BulkDialog
      title={
        bulk.kind === "delete"
          ? t("Delete the matching records")
          : t("Set {field} on the matching records", { field: fieldTitle(bulk.field) })
      }
      total={p.total}
      deletes={
        bulk.kind === "delete"
          ? (n) =>
              t(
                "{count, plural, one {Delete # record that matches this search?} other {Delete # records that match this search?}}",
                { count: n },
              )
          : undefined
      }
      question={(n) =>
        bulk.kind === "delete"
          ? null
          : t(
              "{count, plural, one {Set {field} to {value} on # record that matches this search?} other {Set {field} to {value} on # records that match this search?}}",
              {
                count: n,
                field: fieldTitle(bulk.field),
                value:
                  bulk.field.kind === "bool"
                    ? bulk.value
                      ? t("Yes")
                      : t("No")
                    : optionLabel(String(bulk.value), bulk.field),
              },
            )
      }
      confirmLabel={(n) =>
        bulk.kind === "delete"
          ? t("{count, plural, one {Delete # record} other {Delete # records}}", { count: n })
          : t("{count, plural, one {Change # record} other {Change # records}}", { count: n })
      }
      collect={(o) => p.fetchAll(o)}
      labelOf={(row) => titleOf(model, row, ctx)}
      noun={(n) => nounFor(inSentence(p.title), n)}
      apply={async (row) => {
        const label = titleOf(model, row, ctx);
        const r =
          bulk.kind === "delete"
            ? await call(d.token, `${model.name}.delete`, { id: row.id })
            : await call(d.token, `${model.name}.update`, {
                id: row.id,
                [bulk.field.name]: bulk.value,
              });
        return outcomeOf({ id: row.id, label }, r);
      }}
      onClose={closeBulk}
      onDone={() => {
        clearSelection();
        void d.changed(model.name);
      }}
    />
  );
  const showDialog = p.setDialog;
  useEffect(() => {
    showDialog(bulkDialog);
    // The dialog's inputs are fixed when it opens.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [bulk]);

  /** The value of a cell, as the list draws it. */
  function cellValue(row: Row, f: FieldMeta): ReactNode {
    const v = row[f.name];
    if (isEmpty(v) || isMaskedValue(v)) return <Cell field={f} value={v} />;
    if (f.kind === "ref" && f.to) return <RefText field={f} id={String(v)} />;
    if (f.kind === "select")
      return (
        <UiBadge tone={toneClassOf(f, String(v), model) as `t-${string}`}>
          {optionLabel(String(v), f)}
        </UiBadge>
      );
    const cell = (
      <Cell
        field={f}
        value={v}
        currency={f.kind === "money" ? currencyFor(row) : undefined}
        row={row}
        link={false}
      />
    );
    return <Due level={dueLevel(model, f, row, today)}>{cell}</Due>;
  }

  /**
   * What a record is called in the first column, and the fields that name says. A record without
   * the column's own value (a draft without its number) is named, in a table with the columns
   * `beside`, by what none of them says, else by the model's name.
   */
  function rowName(row: Row, f: FieldMeta | undefined, beside: readonly FieldMeta[]) {
    const choices = titleChoices(model, row, ctx);
    const said = (c: (typeof choices)[number]) =>
      c.used.some((n) => beside.some((x) => x.name === n));
    if (!f || !isEmpty(row[f.name]) || !said(choices[0]!))
      return { text: titleOf(model, row, ctx), used: choices[0]!.used };
    return (
      choices.find((c) => !said(c)) ?? { text: modelTitle(model, ctx.moduleId ?? ""), used: [] }
    );
  }

  /**
   * The muted second line of a table row: what a phone card says of the record, of the fields
   * there is no room for and its name `first` does not say already (U230). The column that names
   * the row (`named`) comes first when it had no room. Nothing where every column fits.
   */
  function rowSub(row: Row, first: FieldMeta): ReactNode {
    if (!noRoom.length) return null;
    const said = mode === "title" ? rowName(row, first, cols).used : [];
    const unsaid = (f: FieldMeta) =>
      noRoom.some((x) => x.name === f.name) && !said.includes(f.name);
    const card = cardMeta(roles, row);
    const lead = named && unsaid(named) && !isEmpty(row[named.name]) ? [named] : [];
    const meta = [...lead, ...card.filter((f) => unsaid(f) && !lead.includes(f))];
    if (!meta.length) return null;
    const read = {
      text: (f: FieldMeta) => shortText(f, row),
      clock: (f: FieldMeta) => clockFor(row, f),
      today,
    };
    return (
      <span className="rowsub">
        <Dotted parts={lineParts(model, roles, row, meta, read)} />
      </span>
    );
  }

  /**
   * The first column, and the title of a phone card: the record's title (titleOf), or the column's
   * own value where the rest of the title has columns of its own. Never a link to another record.
   */
  function firstCell(
    row: Row,
    f: FieldMeta | undefined,
    asTitle = mode === "title",
    beside: readonly FieldMeta[] = [],
  ): ReactNode {
    const v = f ? row[f.name] : undefined;
    const text: ReactNode =
      asTitle || !f ? (
        rowName(row, f, beside).text
      ) : isEmpty(v) ? (
        ""
      ) : f.kind === "ref" && f.to ? (
        d.refText(f.to, String(v))
      ) : (
        <Cell
          field={f}
          value={v}
          row={row}
          link={false}
          currency={f.kind === "money" ? currencyFor(row) : undefined}
        />
      );
    const img = roles.image && !isEmpty(row[roles.image.name]) ? row[roles.image.name] : null;
    const href = recordHref(row);
    // A record without its own value in the column yet (a draft without its number) is named by
    // the rest of its title, greyed: "Draft · Payroll · 31 Dec".
    const unset = asTitle && !!f && isEmpty(v);
    // A record under another is named by its path ("Guide / Checklist"): a long one loses the
    // parents first, not the record's own name.
    const under =
      asTitle &&
      !isEmpty(row.parent_id) &&
      model.fields.some((x) => x.name === "parent_id" && x.to === model.name);
    const own = under && typeof text === "string" ? text.lastIndexOf(" / ") : -1;
    const body = (
      <>
        {img !== null && <BlobThumb id={String(img)} alt="" size={28} className="row-avatar" />}
        {own > 0 && typeof text === "string" ? (
          <span className="rowtitle path" title={text}>
            <span className="parents">{text.slice(0, own)}</span>
            <span className="sep"> / </span>
            <span className="leaf">{text.slice(own + 3)}</span>
          </span>
        ) : (
          <span className={`rowtitle${unset ? " dim" : ""}`}>
            {text === "" ? <span className="dim">—</span> : text}
          </span>
        )}
      </>
    );
    return href ? (
      <a
        className="rowlink"
        href={href}
        tabIndex={-1}
        onClick={rowLinkClick}
        onAuxClick={(e) => e.stopPropagation()}
      >
        {body}
      </a>
    ) : (
      <span className="rowlink">{body}</span>
    );
  }

  const selectAll = (
    <input
      type="checkbox"
      aria-label={t("Select all records")}
      checked={allOn}
      ref={(el) => {
        if (el) el.indeterminate = hasSelection && !allOn;
      }}
      onChange={() => {
        setAllMatching(false);
        setSelected(allOn ? new Set() : new Set(rows.map((r) => r.id)));
      }}
    />
  );

  // A phone says the count beside "All", so the actions get a line of their own (below "Done").
  const selectedCount = <strong>{t("{count} selected", { count: fmt.integer(selCount) })}</strong>;
  const bulkbar = (
    <div className="bulkbar" role="toolbar" aria-label={t("Bulk actions")}>
      {!phone && selectedCount}
      {offerAll && (
        <button className="linkbtn" onClick={() => setAllMatching(true)}>
          {t("Select all {total} matching", { total: fmt.integer(p.total) })}
        </button>
      )}
      {allMatching && (
        <span className="hint" role="status">
          {p.total > BULK_CAP
            ? t("All {total} matching records are selected; bulk actions use the first {cap}.", {
                total: fmt.integer(p.total),
                cap: fmt.integer(BULK_CAP),
              })
            : t("All {total} matching records are selected.", {
                total: fmt.integer(p.total),
              })}
        </span>
      )}
      {offered.primary && (
        <button className="btn small" onClick={() => askAction(offered.primary!)}>
          {actionButton(offered.primary)}
        </button>
      )}
      {offered.actions.some((a) => a !== offered.primary) && (
        <Popover
          label={t("Actions")}
          ariaLabel={t("Run an action on the selected records")}
          className="btn small"
        >
          {(close) => (
            <div className="menu-list">
              {offered.actions
                .filter((a) => a !== offered.primary)
                .map((a) => (
                  <button
                    key={a.action.id}
                    type="button"
                    className={a.danger ? "menu-item danger" : "menu-item"}
                    onClick={() => {
                      close();
                      askAction(a);
                    }}
                  >
                    {actionButton(a)}
                  </button>
                ))}
            </div>
          )}
        </Popover>
      )}
      {p.canUpdate && settableFields.length > 0 && (
        <Popover
          label={t("Set…")}
          ariaLabel={t("Set a field on the selected records")}
          className="btn small"
        >
          {(close) => (
            <div className="menu-list">
              {settableFields.map((f) => (
                <div key={f.name} role="group" aria-label={fieldTitle(f)}>
                  <h4>{fieldTitle(f)}</h4>
                  {(f.kind === "bool" ? ["true", "false"] : (f.options ?? [])).map((o) => (
                    <button
                      key={o}
                      onClick={() => {
                        close();
                        void bulkSet(f, f.kind === "bool" ? o === "true" : o);
                      }}
                    >
                      {f.kind === "bool" ? (o === "true" ? t("Yes") : t("No")) : optionLabel(o, f)}
                    </button>
                  ))}
                </div>
              ))}
            </div>
          )}
        </Popover>
      )}
      {/* A phone has room for icons only; "Done" there ends the selection. */}
      <button
        className={`btn small${phone ? " icon-only" : ""}`}
        disabled={!!exporting}
        onClick={() => void exportCsv()}
        aria-label={phone ? t("Export selected") : undefined}
        title={phone ? t("Export selected") : undefined}
      >
        <Icon name="download" size={13} />
        {!phone && <> {t("Export selected")}</>}
      </button>
      {p.canDelete && (
        <button
          className={`btn small danger-text${phone ? " icon-only" : ""}`}
          onClick={() => (allMatching ? setBulk({ kind: "delete" }) : setDeleting(true))}
          aria-label={phone ? t("Delete") : undefined}
          title={phone ? t("Delete") : undefined}
        >
          <Icon name="trash" size={13} />
          {!phone && <> {t("Delete")}</>}
        </button>
      )}
      {!phone && (
        <button className="linkbtn" onClick={clearSelection}>
          {t("Clear")}
        </button>
      )}
    </div>
  );

  const exportStatus = exporting && (
    <span className="hint" role="status" aria-live="polite">
      {exporting.print
        ? t("Preparing to print {done} of {total}…", {
            done: fmt.integer(exporting.done),
            total: fmt.integer(exporting.total),
          })
        : t("Exporting {done} of {total}…", {
            done: fmt.integer(exporting.done),
            total: fmt.integer(exporting.total),
          })}{" "}
      <button className="linkbtn" onClick={() => (cancelExport.current = true)}>
        {t("Cancel")}
      </button>
    </span>
  );

  const exportButton = (
    <button
      className={`btn small${phone ? " icon-only" : ""}`}
      onClick={() => void exportCsv()}
      aria-label={t("Export all as CSV")}
      title={phone ? t("Export all as CSV") : undefined}
      disabled={!!exporting}
    >
      <Icon name="download" size={13} />
      {!phone && <> {t("Export CSV")}</>}
    </button>
  );

  const printButton = (
    <button className="btn small" onClick={() => void printList()} disabled={!!exporting}>
      <Icon name="printer" size={13} /> {t("Print")}
    </button>
  );

  // The columns that did not fit are counted on the button, named in its tooltip and marked in its
  // menu, so that none looks as if somebody had switched it off (U207).
  const noRoomText = noRoom.length
    ? t("No room for: {names}", { names: fmt.list(noRoom.map(fieldTitle)) })
    : "";
  const columnsMenu = (
    <Popover
      label={
        <>
          <Icon name="columns" size={14} /> {t("Columns")}
          {noRoom.length > 0 && (
            <span className="chip" title={noRoomText}>
              +{fmt.integer(noRoom.length)}
            </span>
          )}
        </>
      }
      ariaLabel={noRoomText ? `${t("Choose columns")}. ${noRoomText}` : t("Choose columns")}
      align="end"
      className="btn small"
    >
      {() => (
        <div className="menu-list colmenu">
          {fields.map((f) => {
            const on = cols.some((c) => c.name === f.name);
            return (
              <label key={f.name} className="fp-item">
                <input
                  type="checkbox"
                  checked={on}
                  disabled={on && cols.length === 1}
                  onChange={(e) => toggleColumn(f, e.target.checked)}
                />
                <span>{fieldTitle(f)}</span>
                {noRoom.some((c) => c.name === f.name) && (
                  <span className="hint noroom">{t("no room")}</span>
                )}
              </label>
            );
          })}
          {withheld.map((f) => (
            <label key={f.name} className="fp-item withheld" title={t("Withheld from you")}>
              <input type="checkbox" checked={false} disabled />
              <span>{fieldTitle(f)}</span>
              <Icon name="lock" size={12} />
              <span className="sr-only">{t("Withheld from you")}</span>
            </label>
          ))}
          {custom && (
            <button className="linkbtn colreset" onClick={resetColumns}>
              {t("Reset columns")}
            </button>
          )}
        </div>
      )}
    </Popover>
  );

  const sortable = useMemo(
    () => listColumns(model, 100_000, { fields }).filter(canSortBy),
    [model, fields],
  );
  const sortMenu = (
    <Popover
      label={
        <>
          <Icon name="sort" size={14} />{" "}
          {shownSort ? fieldTitleByName(shownSort.f, fields) : t("Sort")}
          {shownSort && (
            <span className="sortmark on" aria-hidden="true">
              {shownSort.dir === "desc" ? "▼" : "▲"}
            </span>
          )}
        </>
      }
      ariaLabel={t("Sort by")}
      className="btn small sortbtn"
    >
      {(close) => (
        <div className="menu-list sortmenu" role="group" aria-label={t("Sort by")}>
          <button
            aria-pressed={!state.sort}
            onClick={() => {
              close();
              setState({ ...state, sort: undefined });
            }}
          >
            {t("Default order")}
          </button>
          {sortable.map((f) => {
            const on = state.sort?.f === f.name;
            return (
              <button
                key={f.name}
                aria-pressed={on}
                onClick={() => {
                  close();
                  // Numbers and dates start with the largest, words with A.
                  const first = isNum(f) || f.kind === "date" || f.kind === "datetime";
                  setState({
                    ...state,
                    sort: on
                      ? { f: f.name, dir: state.sort!.dir === "asc" ? "desc" : "asc" }
                      : { f: f.name, dir: first ? "desc" : "asc" },
                  });
                }}
              >
                <span>{fieldTitle(f)}</span>
                {on && (
                  <span className="sortmark on" aria-hidden="true">
                    {state.sort!.dir === "desc" ? "▼" : "▲"}
                  </span>
                )}
              </button>
            );
          })}
        </div>
      )}
    </Popover>
  );

  const selCell = (row: Row, ri: number) => (
    <td
      role="gridcell"
      className="selcol"
      data-r={ri}
      data-c={0}
      tabIndex={pos.r === ri && pos.c === 0 ? 0 : -1}
      onFocus={() => setPos({ r: ri, c: 0 })}
      // The whole cell selects, not only the 17 px box (the box itself has onChange).
      onClick={(e) => {
        if (e.target === e.currentTarget) toggle(row.id);
      }}
    >
      <input
        type="checkbox"
        tabIndex={-1}
        aria-label={t("Select record")}
        checked={allMatching || live.has(row.id)}
        onChange={() => toggle(row.id)}
      />
    </td>
  );

  const pager = p.pager && (
    <Pager
      offset={p.pager.offset}
      limit={p.pager.limit}
      total={p.total}
      busy={p.pager.busy}
      onOffset={p.pager.setOffset}
      onSize={p.pager.setLimit}
    />
  );

  return (
    <div className={`listview${phone ? " phone" : ""}`}>
      <div className="listbar">
        {phone && selecting && (
          <label className="phone-all">
            {selectAll}
            <span>{t("All")}</span>
          </label>
        )}
        {hasSelection
          ? phone
            ? selectedCount
            : bulkbar
          : phone
            ? sortMenu
            : p.canUpdate && (
                <>
                  <button
                    className={`btn small edittoggle${editMode ? " on" : ""}`}
                    onClick={() => setEditMode(!editMode)}
                  >
                    <Icon name="edit" size={13} /> {editMode ? t("Done") : t("Edit in list")}
                  </button>
                  {editMode && (
                    <span className="hint">
                      {t("Click a cell to change it in place; the first column opens the record")}
                    </span>
                  )}
                </>
              )}
        {exportStatus}
        <span className="grow" />
        {phone && (
          <button
            className="btn small"
            aria-pressed={selecting}
            onClick={() => {
              if (selecting) clearSelection();
              setSelecting(!selecting);
            }}
          >
            {selecting ? t("Done") : t("Select")}
          </button>
        )}
        {phone && hasSelection && bulkbar}
        {/* On a phone the page's ⋯ menu exports (ControlPanel onExport). */}
        {!hasSelection && !phone && exportButton}
        {!hasSelection && !phone && printButton}
        {printSheet}
        {!phone && columnsMenu}
      </div>
      <div className="tablewrap" ref={root}>
        <table
          className={`table list${editMode && !phone ? " editmode" : ""}${phone ? "" : " fitted"}`}
          role="grid"
          aria-label={t("{model} list", { model: p.title })}
          aria-rowcount={p.total + 1}
          style={
            phone
              ? undefined
              : { minInlineSize: `${widths.reduce((a, b) => a + b, SELECT_COL_PX)}px` }
          }
        >
          {!phone && (
            <colgroup>
              {showSelect && <col style={{ inlineSize: `${SELECT_COL_PX}px` }} />}
              {cols.map((f, i) => (
                <col key={f.name} style={{ inlineSize: `${widths[i]}px` }} />
              ))}
            </colgroup>
          )}
          <thead className={phone ? "sr-only" : undefined}>
            <tr role="row">
              {showSelect && (
                <th className="selcol" role="columnheader" scope="col">
                  {/* A phone has its own "All" above the cards. */}
                  {!phone && selectAll}
                </th>
              )}
              {phone ? (
                <th role="columnheader" scope="col">
                  {p.title}
                </th>
              ) : (
                cols.map((f, ci) => {
                  const s = shownSort?.f === f.name ? shownSort : undefined;
                  const className = `${isNum(f) ? "num" : ""}${ci === 0 ? " titlecol" : ""}`;
                  // A picture or a file cannot be sorted: its heading is only its name (#89).
                  if (!canSortBy(f))
                    return (
                      <th
                        key={f.name}
                        role="columnheader"
                        scope="col"
                        className={className}
                        title={describeFor(f)}
                      >
                        <span className="thlabel">{fieldTitle(f)}</span>
                      </th>
                    );
                  return (
                    <th
                      key={f.name}
                      role="columnheader"
                      scope="col"
                      aria-sort={
                        s?.dir === "asc" ? "ascending" : s?.dir === "desc" ? "descending" : "none"
                      }
                      className={className}
                      title={describeFor(f)}
                    >
                      <button className="thbtn" onClick={() => sortBy(f)}>
                        <span className="thlabel">{fieldTitle(f)}</span>
                        <span
                          className={`sortmark${s ? (s.chosen ? " on" : " dflt") : ""}`}
                          aria-hidden="true"
                        >
                          {s?.dir === "desc" ? "▼" : "▲"}
                        </span>
                      </button>
                    </th>
                  );
                })
              )}
            </tr>
          </thead>
          <tbody
            ref={grid}
            onKeyDown={onGridKey}
            onMouseDown={(e) => (down.current = { x: e.clientX, y: e.clientY })}
          >
            {items.map((it) =>
              it.t === "group" ? (
                <GroupRow
                  key={it.g.path}
                  g={it.g}
                  phone={phone}
                  showSelect={showSelect}
                  cols={cols}
                  sums={sums}
                  firstSum={firstSum}
                  phoneSum={phoneSum}
                  collapsed={collapsed.has(it.g.path)}
                  sumOf={(f, rs) => <Sum field={f} rows={rs} currencyFor={currencyFor} />}
                  onToggle={() =>
                    setCollapsed((c) => {
                      const n = new Set(c);
                      if (n.has(it.g.path)) n.delete(it.g.path);
                      else n.add(it.g.path);
                      return n;
                    })
                  }
                />
              ) : (
                <tr
                  key={it.row.id}
                  role="row"
                  aria-rowindex={it.ri + 2}
                  aria-selected={allMatching || live.has(it.row.id)}
                  aria-current={it.row.id === p.selectedId || undefined}
                  className={`${it.row.id === p.selectedId ? "current" : ""}${phone ? " lc-row" : ""}`}
                >
                  {showSelect && selCell(it.row, it.ri)}
                  {phone ? (
                    <td
                      role="gridcell"
                      className="lcard"
                      data-r={it.ri}
                      data-c={1}
                      tabIndex={pos.r === it.ri && pos.c === 1 ? 0 : -1}
                      onFocus={() => setPos({ r: it.ri, c: 1 })}
                      onClick={(e) => {
                        if (e.ctrlKey || e.metaKey || e.shiftKey) return openInTab(it.row);
                        open(it.row);
                      }}
                    >
                      <PhoneCard
                        model={model}
                        row={it.row}
                        roles={roles}
                        title={firstCell(it.row, roles.title, true)}
                        route={twoRecordLine ? subtitleOf(model, it.row, ctx) : ""}
                        clock={(f) => clockFor(it.row, f)}
                        text={(f) => shortText(f, it.row)}
                        money={(f) =>
                          f.kind === "money"
                            ? fmt.money(it.row[f.name], currencyFor(it.row))
                            : readText(f, it.row)
                        }
                        today={today}
                      />
                    </td>
                  ) : (
                    cols.map((f, ci) => {
                      const edit = editing?.id === it.row.id && editing.field === f.name;
                      const editable = ci > 0 && canEditCell(it.row, f);
                      return (
                        <td
                          key={f.name}
                          role="gridcell"
                          data-r={it.ri}
                          data-c={ci + 1}
                          data-f={f.name}
                          tabIndex={pos.r === it.ri && pos.c === ci + 1 ? 0 : -1}
                          className={[
                            isNum(f) ? "num" : "",
                            ci === 0 ? "titlecol" : "",
                            f.kind === "ref" ? "refcol" : "",
                            edit ? "editing" : "",
                            editable && editMode ? "editable" : "",
                          ]
                            .filter(Boolean)
                            .join(" ")}
                          onFocus={() => setPos({ r: it.ri, c: ci + 1 })}
                          onClick={(e) => !edit && clickCell(e, it.row, f, ci)}
                          onAuxClick={(e) => auxCell(e, it.row)}
                        >
                          {edit ? (
                            <InlineEdit
                              field={f}
                              row={it.row}
                              currency={currencyOf(it.row, model, ctx, f)}
                              update={
                                isGoverned(model, f)
                                  ? (id, patch) => p.moveState(id, f.name, String(patch[f.name]))
                                  : p.update
                              }
                              optionState={
                                isGoverned(model, f)
                                  ? (o) => {
                                      const m = canMove(
                                        model,
                                        f,
                                        it.row[f.name] as string,
                                        o,
                                        p.title,
                                        it.row,
                                      );
                                      return {
                                        disabled: !m.allowed && !m.current,
                                        title: m.reason || undefined,
                                      };
                                    }
                                  : undefined
                              }
                              advance={(dir) => {
                                const list = editableCols(it.row);
                                const next = list[list.indexOf(f) + dir];
                                setEditing(next ? { id: it.row.id, field: next.name } : null);
                                if (!next) focusCell(it.ri, ci + 1);
                              }}
                              done={() => {
                                setEditing(null);
                                focusCell(it.ri, ci + 1);
                              }}
                            />
                          ) : ci === 0 ? (
                            <>
                              {firstCell(it.row, f, undefined, cols)}
                              {rowSub(it.row, f)}
                            </>
                          ) : (
                            cellValue(it.row, f)
                          )}
                        </td>
                      );
                    })
                  )}
                </tr>
              ),
            )}
          </tbody>
          {(phone ? !!phoneSum : firstSum >= 0) && (
            <tfoot>
              <tr role="row">
                <td
                  colSpan={
                    phone ? (showSelect ? 2 : 1) : (showSelect ? 1 : 0) + Math.max(1, firstSum)
                  }
                  role="gridcell"
                  className="foot-label"
                >
                  <strong>
                    {p.pager && p.total > rows.length ? t("Total on this page") : t("Total")}
                  </strong>{" "}
                  <span className="hint">({fmt.integer(rows.length)})</span>
                  {phone && phoneSum && (
                    <span className="foot-sum amount">
                      <Sum field={phoneSum} rows={rows} currencyFor={currencyFor} />
                      <TakenBack
                        model={model}
                        field={phoneSum}
                        rows={rows}
                        currencyFor={currencyFor}
                      />
                    </span>
                  )}
                </td>
                {!phone &&
                  cols.slice(Math.max(1, firstSum)).map((f, i) => {
                    const on = sums[i + Math.max(1, firstSum)];
                    return (
                      <td
                        key={f.name}
                        role="gridcell"
                        className={`${isNum(f) ? "num" : ""} agg`}
                        data-f={f.name}
                      >
                        {on ? <Sum field={f} rows={rows} currencyFor={currencyFor} /> : ""}
                        {on && f.name === mainSum?.name && (
                          <TakenBack
                            model={model}
                            field={f}
                            rows={rows}
                            currencyFor={currencyFor}
                          />
                        )}
                      </td>
                    );
                  })}
              </tr>
            </tfoot>
          )}
        </table>
      </div>
      {phone && p.canCreate ? (
        // On a phone New is in the bar at the bottom, not floating on the amounts (U120).
        <div className="list-foot">
          {pager}
          <Button
            variant="primary"
            icon="plus"
            className="list-new"
            aria-label={t("New")}
            onClick={() => p.newWith({})}
          />
        </div>
      ) : (
        pager
      )}
      {deleting && (
        <DeleteDialog
          model={model}
          noun={inSentence(p.title)}
          records={selectedRecords}
          onClose={() => setDeleting(false)}
          onDone={() => setSelected(new Set())}
        />
      )}
    </div>
  );
}

/** A group head of a grouped list: the value, its count, and the sums of the columns that add up. */
function GroupRow(p: {
  g: Group;
  phone: boolean;
  showSelect: boolean;
  cols: FieldMeta[];
  sums: boolean[];
  firstSum: number;
  phoneSum?: FieldMeta;
  collapsed: boolean;
  sumOf: (f: FieldMeta, rows: Row[]) => ReactNode;
  onToggle: () => void;
}) {
  const { g } = p;
  const lead = p.phone ? 1 : p.firstSum < 0 ? p.cols.length : Math.max(1, p.firstSum);
  return (
    <tr role="row" className="ghead">
      <td
        colSpan={lead + (p.showSelect ? 1 : 0)}
        role="gridcell"
        style={{ paddingInlineStart: `${0.75 + g.depth * 1.25}rem` }}
      >
        <button className="gbtn" aria-expanded={!p.collapsed} onClick={p.onToggle}>
          <span className={`caret${p.collapsed ? "" : " down"}`}>
            <Icon name="chevron-right" size={13} />
          </span>
          <span className="gname">
            {g.field.kind === "select" && g.key ? <Cell field={g.field} value={g.key} /> : g.label}
          </span>
          <span className="chip">{g.rows.length}</span>
        </button>
        {p.phone && p.phoneSum && (
          <span className="gsum amount">{p.sumOf(p.phoneSum, g.rows)}</span>
        )}
      </td>
      {!p.phone &&
        p.firstSum >= 0 &&
        p.cols.slice(lead).map((f, i) => (
          <td key={f.name} role="gridcell" className={`${isNum(f) ? "num" : ""} agg`}>
            {p.sums[i + lead] ? p.sumOf(f, g.rows) : ""}
          </td>
        ))}
    </tr>
  );
}

/**
 * The total of a column. Amounts in several currencies are never added together: one line shows
 * the company's currency and a button shows the others (MoneySums).
 */
function Sum(p: { field: FieldMeta; rows: Row[]; currencyFor: (row: Row) => string | undefined }) {
  if (p.field.kind !== "money") return <>{formatSumRows(p.field, p.rows)}</>;
  const parts = sumByCurrency(p.rows, p.field.name, p.currencyFor);
  if (parts.length === 1) return <>{fmt.money(parts[0]![1], parts[0]![0])}</>;
  return <MoneySums parts={parts} />;
}

/** States whose amounts stand in a total although the money went back or never moved. */
const TAKEN_BACK = new Set([
  "cancelled",
  "canceled",
  "refunded",
  "reversed",
  "refused",
  "rejected",
]);

/**
 * A state's name inside a sentence. German keeps the capital of a noun, but a state such as
 * "Storniert" or "Verworfen" is a participle and reads in lower case there.
 */
function stateWord(label: string): string {
  return getLang() === "de" && /(t|en)$/.test(label)
    ? label.charAt(0).toLocaleLowerCase("de") + label.slice(1)
    : inSentence(label);
}

/** Under the main total, "of which refunded €99.80" for each such state among the rows (U014). */
function TakenBack(p: {
  model: ModelMeta;
  field: FieldMeta;
  rows: Row[];
  currencyFor: (row: Row) => string | undefined;
}) {
  const status = stateFieldOf(p.model);
  if (!status || p.field.kind !== "money") return null;
  return (status.options ?? [])
    .filter((s) => TAKEN_BACK.has(s))
    .map((s) => {
      const rows = p.rows.filter((r) => r[status.name] === s && Number(r[p.field.name]));
      if (!rows.length) return null;
      return (
        <span key={s} className="foot-part hint">
          {t("of which {state}", { state: stateWord(optionLabel(s, status)) })}{" "}
          <Sum field={p.field} rows={rows} currencyFor={p.currencyFor} />
        </span>
      );
    });
}

/** A ref in a list cell: its label as text, with an arrow that follows it on hover. */
function RefText({ field, id }: { field: FieldMeta; id: string }) {
  const d = useData();
  const to = field.to ?? "";
  const text = d.refText(to, id);
  const target = d.linkTo(to, { id });
  if (!target) return <span className="reftext">{text}</span>;
  return (
    <a
      className="reftext"
      href={target}
      tabIndex={-1}
      onClick={(e) => {
        // The arrow follows the ref, and so do Ctrl, Cmd and Shift; a plain click opens the row.
        if ((e.target as Element).closest(".refgo") || e.ctrlKey || e.metaKey || e.shiftKey)
          e.stopPropagation();
        else e.preventDefault();
      }}
      onAuxClick={(e) => e.stopPropagation()}
    >
      <span className="reftext-label">{text}</span>
      <span className="refgo" title={t("Open {name}", { name: text })} aria-hidden="true">
        <Icon name="external" size={12} />
      </span>
    </a>
  );
}

/** An amount says which one it is where the record has more than one (debit and credit). */
function namedAmount(roles: CardRoles, f: FieldMeta, text: string): string {
  return roles.namedMoney && f.kind === "money" ? `${fieldTitle(f)} ${text}` : text;
}

/**
 * The fields `meta` of a muted line (a phone card, the second line of a list row), each as it
 * reads there: a bare number says which it is ("Reorder level 50"), and so does every date after
 * the first ("Sent on 26 Nov 2026"); the day comes with its start time, a deadline with its colour.
 */
function lineParts(
  model: ModelMeta,
  roles: CardRoles,
  row: Row,
  meta: readonly FieldMeta[],
  read: { text: (f: FieldMeta) => string; clock: (f: FieldMeta) => string; today: string },
): { key: string; node: ReactNode }[] {
  const isDate = (f: FieldMeta) => f.kind === "date" || f.kind === "datetime";
  const firstDate = meta.find(isDate);
  const inLine = (f: FieldMeta) => {
    if (isDate(f)) {
      const at = read.clock(f);
      const text = at ? `${read.text(f)}, ${at}` : read.text(f);
      return f === firstDate ? text : `${fieldTitle(f)} ${text}`;
    }
    if ((f.kind === "number" || f.kind === "decimal") && !shownNumber(displayOf(f), row[f.name]))
      return `${fieldTitle(f)} ${read.text(f)}`;
    return namedAmount(roles, f, read.text(f));
  };
  return meta.map((f) => ({
    key: f.name,
    node: <Due level={dueLevel(model, f, row, read.today)}>{inLine(f)}</Due>,
  }));
}

/** The parts of a muted line with a dot between them that no screen reader reads out. */
function Dotted({ parts }: { parts: readonly { key: string; node: ReactNode }[] }) {
  return parts.map((part, i) => (
    <span key={part.key}>
      {i > 0 && <span aria-hidden="true"> · </span>}
      {part.node}
    </span>
  ));
}

/**
 * A record on a phone: the title in bold with the status on the right; under it the number, the
 * main ref and the date, muted, with the amount on the right.
 */
function PhoneCard(p: {
  model: ModelMeta;
  row: Row;
  roles: CardRoles;
  title: ReactNode;
  /** The package's line of two records, shown in place of them. */
  route: string;
  /** The start time of the day in `f`, when the record has one. */
  clock: (f: FieldMeta) => string;
  text: (f: FieldMeta) => string;
  money: (f: FieldMeta) => string;
  today: string;
}) {
  const { row, roles } = p;
  const state = roles.state && !isEmpty(row[roles.state.name]) ? roles.state : undefined;
  // A title made of the ref and the date (a draft without its number) already says them.
  const bare = !!roles.title && isEmpty(row[roles.title.name]);
  const meta = cardMeta(roles, row).filter(
    (f) => !bare || (f.kind !== "ref" && f.kind !== "date" && f.kind !== "datetime"),
  );
  const amount =
    roles.money && !isEmpty(row[roles.money.name])
      ? namedAmount(roles, roles.money, p.money(roles.money))
      : "";
  const routed = (f: FieldMeta) => !!p.route && f.kind === "ref" && roles.subtitle.includes(f);
  const parts = lineParts(
    p.model,
    roles,
    row,
    meta.filter((f) => !routed(f)),
    p,
  );
  if (p.route) {
    const at = meta.findIndex(routed);
    parts.splice(at < 0 ? parts.length : at, 0, { key: "route", node: <span>{p.route}</span> });
  }
  return (
    <div className="lc">
      <div className="lc-top">
        <span className="lc-title">{p.title}</span>
        {state && (
          <UiBadge tone={toneClassOf(state, String(row[state.name]), p.model) as `t-${string}`}>
            {optionLabel(String(row[state.name]), state)}
          </UiBadge>
        )}
      </div>
      {(parts.length > 0 || amount) && (
        <div className="lc-sub">
          <span className="lc-meta">
            <Dotted parts={parts} />
          </span>
          {amount && <span className="lc-money amount">{amount}</span>}
        </div>
      )}
    </div>
  );
}
