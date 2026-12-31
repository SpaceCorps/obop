/**
 * The time grid (plan 3.5, Timesheets): one line per task, one column per day of a month or week, hours in
 * the cells, with day and line totals. A model fits it when it has a ref, a date and minutes shown
 * as a duration (gridModel.ts `gridSpecOf`); the package asks for it with `default_view = "grid"`.
 *
 * Every keystroke that counts is a command (OR-4): typing hours into an empty cell runs
 * `<model>.create`, changing them `<model>.update` (the minutes alone), clearing them
 * `<model>.delete`, and Submit runs the status action from the first option (`submit`) on
 * each draft of the period, one call each. A cell with more than one entry, or one that is no longer
 * a draft, is not typed over: it opens the entry instead. "Everyone" groups the lines by person,
 * with each one's sums, and names the employees who have no entry yet.
 *
 * On a phone the period is a strip of days with their totals, and the lines of the chosen day
 * are a list with one large box each.
 */
import { useEffect, useId, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { compareText, fmt, t } from "@obop/ui";
import { notifySent } from "../approvals/sent.ts";
import { LOAD_LIMIT, getTime, search, type Command, type Row, type ServerFilter } from "../api.ts";
import { useData } from "../data.tsx";
import { todayIn, addDays } from "../filters.ts";
import { personName } from "../format.ts";
import { durationClock, durationText } from "../inputs/display.ts";
import { RefPicker } from "../inputs/RefPicker.tsx";
import { actionTitle, fieldTitle } from "../labels.ts";
import { PHONE_QUERY, useMedia } from "../media.ts";
import { serverMessage } from "../serverMessage.ts";
import { useRoute } from "../route.ts";
import { Button, Icon, Notice, Segmented } from "../ui.tsx";
import {
  buildGrid,
  cellEditable,
  cellPlan,
  daySumText,
  gridSpecOf,
  groupByOwner,
  minutesOf,
  parseCellHours,
  seesOthers,
  submittable,
  monthDays,
  shiftMonth,
  weekDays,
  weekStart,
  type GridLine,
  type GridSpec,
  type OwnerGroup,
} from "./gridModel.ts";
import type { ViewProps } from "./types.ts";
import { reviewTime } from "./timeReview.ts";
import { TimeReview } from "./TimeReview.tsx";
import "./grid.css";

/** What became of a typed cell: `why` says why its text was not taken. */
type Committed = "saved" | "same" | { why: string };
/** A cell whose text was not taken: what was typed, and why. */
type Wrong = { text: string; why: string };
/**
 * The entries of the period `key`: null when none were read. `error` says why the last read failed,
 * and is empty while they are asked for again; with one, `rows` may be out of date.
 */
type Loaded = { key: string; rows: Row[] | null; error?: string };

const withRow = (rows: Row[], row: Row): Row[] =>
  rows.some((r) => r.id === row.id) ? rows.map((r) => (r.id === row.id ? row : r)) : [...rows, row];

const me = (): string => {
  try {
    return sessionStorage.getItem("obop-user") ?? "";
  } catch {
    return "";
  }
};

const dayDate = (day: string) => new Date(`${day}T12:00:00Z`);
const weekdayShort = (day: string) =>
  fmt.dateOf(dayDate(day), { weekday: "short", timeZone: "UTC" });
const dayNumber = (day: string) => fmt.dateOf(dayDate(day), { day: "numeric", timeZone: "UTC" });
const dayLong = (day: string) =>
  fmt.dateOf(dayDate(day), { weekday: "long", day: "numeric", month: "long", timeZone: "UTC" });
const weekend = (day: string) => [0, 6].includes(dayDate(day).getUTCDay());
const hours = (m: number) => (m ? durationText(m) : "");

/** "Nov 9 – 15, 2026": the week as a heading. */
function weekHeading(days: readonly string[]): string {
  const a = dayDate(days[0]!);
  const b = dayDate(days[6]!);
  try {
    return new Intl.DateTimeFormat(fmt.locale, {
      day: "numeric",
      month: "short",
      year: "numeric",
      timeZone: "UTC",
    }).formatRange(a, b);
  } catch {
    return `${days[0]} – ${days[6]}`;
  }
}

/** The status action that moves a draft on (`submit`): from the first option of the status field. */
function submitActionOf(actions: readonly Command[], spec: GridSpec): Command | undefined {
  if (!spec.state) return undefined;
  const first = spec.state.options![0];
  const from = actions.filter((a) => a.field === spec.state!.name && a.from === first);
  return from.find((a) => a.ui?.primary) ?? from[0];
}

/**
 * Every entry of the period, read a page at a time. The grid adds them up, and a sum over the first
 * page alone would be wrong without saying so, so nothing is shown before all of them are read.
 */
export async function weekRows(token: string, model: string, filter: ServerFilter[]) {
  const rows: Row[] = [];
  for (;;) {
    const r = await search(token, model, { filter, limit: LOAD_LIMIT, offset: rows.length });
    if ("error" in r) return r;
    rows.push(...r.rows);
    if (rows.length >= r.total || !r.rows.length) return { rows };
  }
}

export function GridView(p: ViewProps) {
  const d = useData();
  const [route, goTo] = useRoute();
  const spec = useMemo(() => gridSpecOf(p.model, p.fields), [p.model, p.fields]);
  const phone = useMedia(PHONE_QUERY);
  const user = me();
  const today = todayIn(getTime().zone);
  const weekly =
    /^\d{4}-\d{2}-\d{2}$/.test(route.week) && Number.isFinite(dayDate(route.week).getTime());
  const month = /^\d{4}-(0[1-9]|1[0-2])$/.test(route.month ?? "")
    ? route.month!
    : today.slice(0, 7);
  const monday = weekStart(weekly ? route.week : today);
  const days = useMemo(
    () => (weekly ? weekDays(monday) : monthDays(month)),
    [weekly, monday, month],
  );
  const periodName = weekly ? t("Week") : t("Month");
  const [picked, setPicked] = useState(today);
  const pickedDay = days.includes(picked) ? picked : days[0]!;
  // Only the signed-in person's entries, unless they choose to see everyone's (a manager).
  const scope = route.tab === "team" && seesOthers(p.model) ? "all" : "mine";
  const setScope = (v: "mine" | "all") => goTo({ ...route, tab: v === "all" ? "team" : "" });
  function navigate(day: string, week = weekly) {
    setPicked(day);
    goTo({ ...route, week: week ? weekStart(day) : "", month: week ? "" : day.slice(0, 7) });
  }
  function shift(delta: number) {
    navigate(weekly ? addDays(pickedDay, delta * 7) : shiftMonth(month, delta) + "-01");
  }
  const [extra, setExtra] = useState<{ ref: string; owner: string }[]>([]);
  const [adding, setAdding] = useState("");
  const [busy, setBusy] = useState(false);
  const [folded, setFolded] = useState<ReadonlySet<string>>(() => new Set());
  const unfold = (owner: string) =>
    setFolded((f) => (f.has(owner) ? new Set([...f].filter((x) => x !== owner)) : f));
  const [loaded, setLoaded] = useState<Loaded | null>(null);
  // What was saved here. A read that began before a save may be answered without it.
  const saved = useRef<Row[]>([]);
  const heading = useRef<HTMLHeadingElement>(null);
  // Below 360 px the strip of days scrolls inside itself: keep the chosen day in view.
  const strip = useRef<HTMLDivElement>(null);
  const scroll = useRef<HTMLDivElement>(null);

  const mine = scope === "mine" && !!spec?.owner && !!user;
  const filter = useMemo<ServerFilter[] | null>(() => {
    if (!spec || !p.server) return null;
    const f: ServerFilter[] = [
      ...p.server.filter,
      { field: spec.day.name, op: "gte", value: days[0] },
      { field: spec.day.name, op: "lte", value: days.at(-1) },
    ];
    if (mine) f.push({ field: spec.owner!.name, op: "eq", value: user });
    return f;
  }, [spec, p.server, days, mine, user]);
  const key = JSON.stringify(filter);

  useEffect(() => {
    if (!filter) return;
    let live = true;
    const before = saved.current.length;
    // The failure of another period is over: coming back to it asks again.
    setLoaded((was) => (was?.error !== undefined && was.key !== key ? null : was));
    void weekRows(d.token, p.model.name, filter).then((r) => {
      if (!live) return;
      setLoaded((was) =>
        "error" in r
          ? { key, rows: was?.key === key ? was.rows : null, error: r.error }
          : { key, rows: saved.current.slice(before).reduce(withRow, r.rows) },
      );
    });
    return () => {
      live = false;
    };
    // d.mutations: ask again after every write, ours or another screen's.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key, d.token, d.mutations, p.model.name]);

  const here = loaded?.key === key ? loaded : null;
  // Without a filter the browser holds the records (a search the server cannot answer).
  const read = filter ? here?.rows : p.rows;
  const rows = useMemo<Row[]>(
    () => (spec && read ? read.filter((r) => !mine || r[spec.owner!.name] === user) : []),
    [spec, read, mine, user],
  );
  // Whether it is known what is there. If not, nothing is typed, submitted or added up: a cell that
  // looks empty may have an entry, and its hours would be written twice.
  const ready = !filter || (!!here && here.error === undefined);
  const failed = filter && here?.error;
  const gone = !!failed && !read;
  useEffect(() => {
    const box = scroll.current;
    const cell = box?.querySelector<HTMLElement>("thead .today");
    if (box) box.scrollLeft = cell ? Math.max(0, cell.offsetLeft - box.clientWidth / 2) : 0;
  }, [days, phone, gone]);
  useEffect(() => {
    const s = strip.current;
    const tab = s?.querySelector<HTMLElement>('[aria-selected="true"]');
    if (s && tab && s.scrollWidth > s.clientWidth)
      s.scrollLeft = tab.offsetLeft - (s.clientWidth - tab.offsetWidth) / 2;
  }, [pickedDay, phone, weekly, gone]);

  const grid = useMemo(
    () =>
      spec
        ? buildGrid(
            rows,
            spec,
            days,
            // A line added by hand waits for the entries too, which may be its own.
            read ? extra.filter((x) => !spec.owner || !mine || x.owner === user) : [],
          )
        : null,
    [rows, spec, days, read, extra, mine, user],
  );
  const entries = useMemo(
    () => grid?.lines.flatMap((l) => Object.values(l.cells).flat()) ?? [],
    [grid],
  );
  const findings = useMemo(
    () => (p.model.name === "timesheets_entry" ? reviewTime(entries) : []),
    [entries, p.model.name],
  );
  const review = ready && p.model.name === "timesheets_entry" && (
    <TimeReview
      entries={entries}
      findings={findings}
      days={days}
      team={!mine}
      canApprove={p.model.actions.some((a) => a.id === "timesheets_entry.approve")}
      filtered={!filter || !!p.server?.filter.length}
      open={p.onOpen}
    />
  );
  const submit = spec ? submitActionOf(p.model.actions, spec) : undefined;
  // Each person submits their own period: a manager who looks at everyone's submits only theirs.
  const drafts =
    ready && grid && spec
      ? submittable(grid, spec).filter((r) => !spec.owner || r[spec.owner.name] === user)
      : [];

  // After "Add a line" the cursor goes into that line, so that what is typed next is its hours:
  // today's cell, else the first day of the period that takes typing; on a phone the chosen day.
  const root = useRef<HTMLDivElement>(null);
  const [wanted, setWanted] = useState<{ line: string; day?: string } | null>(null);
  useEffect(() => {
    const line = grid?.lines.find((l) => l.key === wanted?.line);
    if (!wanted || !line || !spec) return;
    const day =
      wanted.day ??
      (phone
        ? pickedDay
        : ([today, ...days].find((d) => days.includes(d) && cellEditable(line.cells[d]!, spec)) ??
          days[0]));
    const cell = [...root.current!.querySelectorAll<HTMLElement>("[data-line]")].find(
      (el) => el.dataset.line === line.key && el.dataset.day === day,
    );
    cell?.focus();
    cell?.scrollIntoView?.({ block: "nearest" });
    setWanted(null);
  }, [wanted, grid, spec, phone, pickedDay, today, days]);

  // Cells whose text was not taken keep it, by line and day, until it is right or Escape.
  const [wrong, setWrong] = useState<Record<string, Wrong>>({});
  const markCell = (id: string, to: Wrong | null) =>
    setWrong((w) => {
      if (to) return { ...w, [id]: to };
      if (!(id in w)) return w;
      const { [id]: _, ...rest } = w;
      return rest;
    });

  if (!spec || !grid) {
    return (
      <div className="tsgrid-empty">
        <p className="hint">
          {t("These records have no task, day and time to lay out as a week.")}
        </p>
      </div>
    );
  }

  const lineTitle = (l: GridLine) => d.refText(spec.line.to ?? "", l.ref);
  // What the line's record belongs to, under its name: the project of a task (its first ref).
  const lineModel = spec.line.to ? d.models.get(spec.line.to)?.model : undefined;
  const parent = lineModel?.fields.find((f) => f.kind === "ref" && f.to && f.to !== p.model.name);
  const parentLine = (l: GridLine) => {
    if (!parent?.to || !spec.line.to) return null;
    const id = d.store.peek(spec.line.to)?.find((r) => r.id === l.ref)?.[parent.name];
    return typeof id === "string" && id ? (
      <span className="tsgrid-parent">{d.refText(parent.to, id)}</span>
    ) : null;
  };

  /** Type `text` into the cell of line `l` on `day`. */
  const commit = async (l: GridLine, day: string, text: string): Promise<Committed> => {
    if (!ready) return { why: t("Could not load records") };
    const typed = text.trim();
    const minutes = typed === "" ? null : parseCellHours(typed);
    if (typed !== "" && (minutes === null || minutes > 1440))
      return { why: t("Type hours as 8, 1.5 or 1:30, at most 24.") };
    const plan = cellPlan(l.cells[day] ?? [], minutes, spec);
    if (plan.kind === "none" || plan.kind === "locked") return "same";
    setBusy(true);
    const m = p.model.name;
    const r =
      plan.kind === "create"
        ? await d.run(`${m}.create`, {
            [spec.line.name]: l.ref,
            [spec.day.name]: day,
            [spec.value.name]: plan.minutes,
            ...(spec.owner && l.owner && l.owner !== user ? { [spec.owner.name]: l.owner } : {}),
          })
        : plan.kind === "update"
          ? await d.run(`${m}.update`, { id: plan.id, [spec.value.name]: plan.minutes })
          : await d.run(`${m}.delete`, { id: plan.id });
    setBusy(false);
    if (r.kind === "error") return { why: serverMessage(r.message) };
    if (r.kind === "approval") {
      notifySent(d.notify, r.planId);
      return "same";
    }
    // Shown from the answer of the save, not only once the period is read again: that takes time and
    // can fail, and the cell would be empty for a second entry.
    const row = r.value as Row | undefined;
    if (plan.kind !== "delete" && row?.id) {
      saved.current.push(row);
      setLoaded((was) => (was?.rows ? { ...was, rows: withRow(was.rows, row) } : was));
    }
    return "saved";
  };

  const submitPeriod = async () => {
    if (!submit || !drafts.length) return;
    // The period is not sent without a cell that was not taken: the cursor goes to the first one.
    for (const l of grid.lines)
      for (const day of days)
        if (wrong[`${l.key}|${day}`] && p.canUpdate && cellEditable(l.cells[day]!, spec)) {
          setPicked(day);
          unfold(l.owner);
          setWanted({ line: l.key, day });
          return;
        }
    const ids = new Set(drafts.map((r) => r.id));
    if (
      findings.some((f) => ids.has(f.entry.id)) &&
      !(await d.confirm(
        t("Some entries need review. Submit them anyway?"),
        t("Submit anyway"),
        t("Check entries"),
      ))
    )
      return;
    setBusy(true);
    let done = 0;
    let failed = "";
    for (const r of drafts) {
      const out = await d.run(submit.id, { id: r.id });
      if (out.kind === "error") failed ||= serverMessage(out.message);
      else done += 1;
    }
    setBusy(false);
    if (failed) d.notify(failed, "error");
    if (done) {
      const label = t("{count, plural, one {# entry submitted} other {# entries submitted}}", {
        count: done,
      });
      d.notify(
        submit.to === "submitted" ? t("{label}, waiting for approval", { label }) : label,
        "ok",
      );
    }
  };

  const addLine = (ref: string) => {
    setAdding("");
    if (!ref) return;
    // A line added by hand is the signed-in person's: what is typed into it is theirs.
    const owner = spec.owner ? user : "";
    setExtra((x) =>
      x.some((y) => y.ref === ref && y.owner === owner) ? x : [...x, { ref, owner }],
    );
    unfold(owner);
    setWanted({ line: `${ref}|${owner}` });
  };

  // Only for a person who can see others' entries (a manager); for the rest Everyone is Mine.
  const scopeSwitch =
    spec.owner && seesOthers(p.model) ? (
      <Segmented
        label={t("Whose time")}
        value={scope}
        onChange={setScope}
        options={[
          { value: "mine", label: t("Mine"), icon: "user" },
          { value: "all", label: t("Everyone"), icon: "users" },
        ]}
      />
    ) : null;

  const count = ready ? String(drafts.length) : "…";
  const submitButton =
    submit && p.canUpdate ? (
      <Button
        variant={drafts.length ? "primary" : "secondary"}
        icon="check"
        disabled={busy || drafts.length === 0}
        onClick={() => void submitPeriod()}
      >
        {ready && !drafts.length
          ? t("Nothing to submit")
          : weekly
            ? t("{action} week ({count})", { action: actionTitle(submit), count })
            : t("Submit month ({count})", { count })}
      </Button>
    ) : null;

  const adder = p.canCreate ? (
    <div className="tsgrid-add">
      <span className="tsgrid-add-label">
        <Icon name="plus" size={16} />
        {t("Add a line")}
      </span>
      <div className="tsgrid-add-pick">
        <RefPicker
          field={spec.line}
          value={adding}
          onChange={(v) => addLine(String(v ?? ""))}
          readOnly={!ready}
          compact
        />
      </div>
    </div>
  ) : null;

  const nav = (
    <div className="viewbar tsgrid-bar">
      <Segmented
        label={t("Period")}
        value={weekly ? "week" : "month"}
        onChange={(v) => navigate(pickedDay, v === "week")}
        options={[
          { value: "month", label: t("Month") },
          { value: "week", label: t("Week") },
        ]}
      />
      <div className="calnav" role="group" aria-label={t("Navigate")}>
        <button
          className="icon-btn"
          aria-label={weekly ? t("Previous week") : t("Previous month")}
          onClick={() => shift(-1)}
        >
          <Icon name="chevron-left" size={16} />
        </button>
        <button
          className="btn small"
          onClick={() => {
            navigate(today);
          }}
        >
          {weekly ? t("This week") : t("This month")}
        </button>
        <button
          className="icon-btn"
          aria-label={weekly ? t("Next week") : t("Next month")}
          onClick={() => shift(1)}
        >
          <Icon name="chevron-right" size={16} />
        </button>
      </div>
      <h2 className="calhead" aria-live="polite" ref={heading} tabIndex={-1}>
        {weekly
          ? weekHeading(days)
          : fmt.dateOf(dayDate(days[0]!), { month: "long", year: "numeric", timeZone: "UTC" })}
      </h2>
      <span className="grow" />
      {scopeSwitch}
      {!phone && submitButton}
    </div>
  );

  const notice = failed && (
    <Notice
      tone="danger"
      title={t("Could not load records")}
      action={
        <Button
          onClick={() => {
            // The button that was pressed goes away.
            heading.current?.focus();
            setLoaded((was) => was && { ...was, error: "" });
            d.refreshAll();
          }}
        >
          {t("Try again")}
        </Button>
      }
    >
      {serverMessage(failed)}
    </Notice>
  );

  // Workers are named by the employee linked to their login (personName, S7).
  const employees =
    spec.owner && !mine && d.models.has("hr_employee") ? d.store.peek("hr_employee") : undefined;
  // Everyone: the lines by person, who are named once, above their lines.
  const grouped = scope === "all" && !!spec.owner;
  const groups = grouped ? groupByOwner(grid, spec, days, personName) : [];
  const ownerLine = (l: GridLine) =>
    !grouped && spec.owner && (!mine || l.owner !== user) && l.owner ? (
      <span className="tsgrid-owner" title={l.owner}>
        {personName(l.owner)}
      </span>
    ) : null;
  // Who has no entry this period, known only when every entry was read: no search
  // narrows them and no row rule holds any back. A person with a line added by hand has a head row
  // already.
  const whole = ready && !!filter && !p.server!.filter.length && p.model.access?.sees_all !== false;
  const idle =
    grouped && whole
      ? (employees ?? [])
          .flatMap((e) => {
            const login = typeof e.user === "string" ? e.user : "";
            const at = grid.lines.some((l) => l.owner === login);
            return login && !at && (e.state ?? "active") === "active" ? [login] : [];
          })
          .sort((a, b) => compareText(personName(a), personName(b)))
      : [];
  const toggle = (owner: string) =>
    setFolded((f) => {
      const next = new Set(f);
      if (!next.delete(owner)) next.add(owner);
      return next;
    });
  const foldButton = (g: OwnerGroup) => (
    <button
      type="button"
      className="tsgrid-fold"
      aria-expanded={!folded.has(g.owner)}
      title={g.owner}
      onClick={() => toggle(g.owner)}
    >
      <span className={`caret${folded.has(g.owner) ? "" : " down"}`}>
        <Icon name="chevron-right" size={14} />
      </span>
      {personName(g.owner)}
    </button>
  );
  // A line of an entry that names no person stands alone, under no head.
  const shownLines = (g: OwnerGroup) => (g.owner && folded.has(g.owner) ? [] : g.lines);

  // A search finds entries, but none of them in this period (or none of this person's): say so,
  // instead of "No time recorded" over the entries the search counts (U223).
  const elsewhere = ready && !!p.server?.filter.length && p.total > 0;
  const empty =
    !failed &&
    (!ready || grid.lines.length === 0) &&
    (elsewhere ? (
      <div className="tsgrid-none hint">
        <p>
          {!weekly
            ? t("No matching time entries this month.")
            : mine
              ? t(
                  "{count, plural, one {# entry matches the search} other {# entries match the search}}, none of yours in this week.",
                  { count: p.total },
                )
              : t(
                  "{count, plural, one {# entry matches the search} other {# entries match the search}}, none in this week.",
                  { count: p.total },
                )}
        </p>
        <div className="actionrow">
          {mine && !!scopeSwitch && (
            <Button size="sm" onClick={() => setScope("all")}>
              {t("Everyone")}
            </Button>
          )}
          <Button size="sm" onClick={() => goTo({ ...route, view: "list" })}>
            {t("Show in the list")}
          </Button>
        </div>
      </div>
    ) : (
      <p className="tsgrid-none hint">
        {ready
          ? weekly
            ? t("No time recorded this week yet. Add a line to start.")
            : t("No time recorded this month yet. Add a line to start.")
          : t("Loading…")}
      </p>
    ));
  const busyNow = (!ready && !failed) || busy || undefined;
  /** A sum, once it is known. */
  const sum = (minutes: number, text: (m: number) => string = durationText) =>
    ready ? text(minutes) : "…";
  const daySum = (minutes: number) => (ready ? hours(minutes) : "");

  if (gone)
    return (
      <div ref={root} className={phone ? "tsgrid tsgrid-phone" : "tsgrid"}>
        {nav}
        {notice}
      </div>
    );

  if (phone) {
    const item = (l: GridLine) => (
      <li key={l.key} className="tsgrid-item">
        <div className="tsgrid-item-text">
          <span className="tsgrid-task">{lineTitle(l)}</span>
          {parentLine(l)}
          {ownerLine(l)}
        </div>
        <Cell
          key={pickedDay}
          line={l}
          day={pickedDay}
          spec={spec}
          label={t("{task} on {day}", { task: lineTitle(l), day: dayLong(pickedDay) })}
          disabled={!p.canUpdate}
          held={!ready}
          commit={commit}
          wrong={wrong[`${l.key}|${pickedDay}`]}
          mark={(to) => markCell(`${l.key}|${pickedDay}`, to)}
          onOpen={p.onOpen}
        />
      </li>
    );
    return (
      <div
        ref={root}
        className={weekly ? "tsgrid tsgrid-phone" : "tsgrid tsgrid-phone tsgrid-month"}
        aria-busy={busyNow}
      >
        {nav}
        {notice}
        {review}
        <div
          ref={strip}
          className="tsgrid-days"
          role="tablist"
          aria-label={weekly ? t("Days of the week") : t("Days of the month")}
        >
          {days.map((day) => (
            <button
              key={day}
              role="tab"
              aria-selected={day === pickedDay}
              className={`tsgrid-day${day === today ? " today" : ""}`}
              onClick={() => setPicked(day)}
            >
              <span className="tsgrid-dname">{weekdayShort(day)}</span>
              <span className="tsgrid-dnum">{dayNumber(day)}</span>
              <span className="tsgrid-dsum num">
                {sum(grid.dayTotals[day] ?? 0, daySumText) || "·"}
              </span>
            </button>
          ))}
        </div>
        <div className="tsgrid-dayhead">
          <h3>{dayLong(pickedDay)}</h3>
          <span className="num">{sum(grid.dayTotals[pickedDay] ?? 0)}</span>
        </div>
        {empty}
        <ul className="tsgrid-list">
          {grouped
            ? groups.flatMap((g) => [
                g.owner && (
                  <li key={g.owner} className="tsgrid-person">
                    {foldButton(g)}
                    <span className="num">
                      {sum(g.dayTotals[pickedDay] ?? 0)} · {periodName} {sum(g.total)}
                    </span>
                  </li>
                ),
                ...shownLines(g).map(item),
              ])
            : grid.lines.map(item)}
          {idle.map((login) => (
            <li key={login} className="tsgrid-person">
              <span title={login}>{personName(login)}</span>
              <span className="hint">{t("No time yet")}</span>
            </li>
          ))}
        </ul>
        {adder}
        <div className="tsgrid-foot">
          <span>
            {periodName} <strong className="num">{sum(grid.total)}</strong>
          </span>
          {submitButton}
        </div>
      </div>
    );
  }

  const row = (l: GridLine) => (
    <tr key={l.key}>
      <th scope="row" className="tsgrid-line">
        <span className="tsgrid-task">{lineTitle(l)}</span>
        {parentLine(l)}
        {ownerLine(l)}
      </th>
      {days.map((day) => (
        <td
          key={day}
          className={`${day === today ? "today" : ""}${weekend(day) ? " weekend" : ""}`}
        >
          <Cell
            line={l}
            day={day}
            spec={spec}
            label={t("{task} on {day}", { task: lineTitle(l), day: dayLong(day) })}
            disabled={!p.canUpdate}
            held={!ready}
            commit={commit}
            wrong={wrong[`${l.key}|${day}`]}
            mark={(to) => markCell(`${l.key}|${day}`, to)}
            onOpen={p.onOpen}
          />
        </td>
      ))}
      <td className="tsgrid-total num">{daySum(l.total)}</td>
    </tr>
  );
  return (
    <div ref={root} className={weekly ? "tsgrid" : "tsgrid tsgrid-month"} aria-busy={busyNow}>
      {nav}
      {notice}
      {review}
      <div ref={scroll} className="tsgrid-scroll">
        <table className="tsgrid-table">
          <thead>
            <tr>
              <th scope="col" className="tsgrid-linehead">
                {fieldTitle(spec.line)}
              </th>
              {days.map((day) => (
                <th
                  key={day}
                  scope="col"
                  className={`tsgrid-dayhead-cell${day === today ? " today" : ""}${weekend(day) ? " weekend" : ""}`}
                >
                  <span className="tsgrid-dname">{weekdayShort(day)}</span>
                  <span className="tsgrid-dnum">{dayNumber(day)}</span>
                </th>
              ))}
              <th scope="col" className="tsgrid-total">
                {t("Total")}
              </th>
            </tr>
          </thead>
          <tbody>
            {grouped
              ? groups.flatMap((g) => [
                  g.owner && (
                    <tr key={g.owner} className="tsgrid-person">
                      <th scope="row" className="tsgrid-line">
                        {foldButton(g)}
                      </th>
                      {days.map((day) => (
                        <td key={day} className="num">
                          {daySum(g.dayTotals[day] ?? 0)}
                        </td>
                      ))}
                      <td className="tsgrid-total num">{sum(g.total)}</td>
                    </tr>
                  ),
                  ...shownLines(g).map(row),
                ])
              : grid.lines.map(row)}
            {idle.map((login) => (
              <tr key={login} className="tsgrid-person">
                <th scope="row" className="tsgrid-line" title={login}>
                  {personName(login)}
                </th>
                <td className="hint" colSpan={days.length + 1}>
                  {t("No time yet")}
                </td>
              </tr>
            ))}
          </tbody>
          <tfoot>
            <tr>
              <th scope="row">{t("Total")}</th>
              {days.map((day) => (
                <td
                  key={day}
                  className={`num${day === today ? " today" : ""}${weekend(day) ? " weekend" : ""}`}
                >
                  {daySum(grid.dayTotals[day] ?? 0)}
                </td>
              ))}
              <td className="tsgrid-total num">{sum(grid.total)}</td>
            </tr>
          </tfoot>
        </table>
        {empty}
      </div>
      {adder}
    </div>
  );
}

/** One cell: a box for hours, or the hours of entries that are not typed over (a link to them). */
function Cell(p: {
  line: GridLine;
  day: string;
  spec: GridSpec;
  label: string;
  disabled: boolean;
  /** It is not known what is in the cell: it is read only, but a text already begun stays. */
  held: boolean;
  commit: (l: GridLine, day: string, text: string) => Promise<Committed>;
  wrong: Wrong | undefined;
  mark: (to: Wrong | null) => void;
  onOpen: (id: string) => void;
}) {
  const whyId = useId();
  const entries = p.line.cells[p.day] ?? [];
  const minutes = entries.reduce((n, r) => n + minutesOf(r, p.spec), 0);
  // Read as "7 h 45"; typed as "7:45" once the box has the focus.
  const shown = minutes ? durationClock(minutes) : "";
  const [text, setText] = useState(shown);
  const [focused, setFocused] = useState<false | "read" | "type">(false);
  // What the box held when it was entered: left as it was, it says nothing about the entry, which
  // may have come or changed in the meantime.
  const began = useRef("");
  // What was typed, shown until the server's answer changes the cell (or the write fails).
  const [pending, setPending] = useState<string | null>(null);
  const saving = useRef(false);
  // Escape puts the old value back: the blur that follows must not save what was typed.
  const cancelled = useRef(false);
  useEffect(() => setPending(null), [minutes]);

  if (!cellEditable(entries, p.spec) || p.disabled) {
    const one = entries.length === 1 ? entries[0]! : null;
    const why =
      entries.length > 1
        ? t("{count} entries: open the list to change them", { count: String(entries.length) })
        : t("No longer a draft: open it to see why");
    return entries.length ? (
      <button
        type="button"
        className="tsgrid-locked num"
        data-line={p.line.key}
        data-day={p.day}
        title={p.disabled ? p.label : why}
        aria-label={`${p.label}: ${durationText(minutes)}`}
        onClick={() => one && p.onOpen(one.id)}
        disabled={!one}
      >
        {!p.disabled && <Icon name="lock" size={12} />}
        {durationText(minutes)}
      </button>
    ) : (
      <span className="tsgrid-blank" aria-hidden="true" />
    );
  }

  const save = async () => {
    if (cancelled.current) {
      cancelled.current = false;
      return;
    }
    if (text === began.current && (p.held || !p.wrong)) return;
    if (saving.current) return;
    saving.current = true;
    const typed = text;
    setPending(typed);
    const out = await p.commit(p.line, p.day, typed);
    saving.current = false;
    if (out !== "saved") setPending(null);
    p.mark(typeof out === "object" ? { text: typed, why: out.why } : null);
  };
  const onKey = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key === "Enter") {
      e.preventDefault();
      e.currentTarget.blur();
    } else if (e.key === "Escape") {
      e.preventDefault();
      cancelled.current = true;
      setText(shown);
      p.mark(null);
      setFocused(false);
      e.currentTarget.blur();
    }
  };
  return (
    <>
      <input
        className={`tsgrid-input num${minutes ? " filled" : ""}`}
        type="text"
        inputMode="decimal"
        data-line={p.line.key}
        data-day={p.day}
        aria-label={p.label}
        aria-invalid={p.wrong ? true : undefined}
        aria-describedby={p.wrong ? whyId : undefined}
        readOnly={p.held && focused !== "type"}
        placeholder="0:00"
        title={t("Hours: 8, 1.5 or 1:30")}
        value={
          focused ? text : (pending ?? p.wrong?.text ?? (minutes ? durationText(minutes) : ""))
        }
        onFocus={(e) => {
          const start = p.wrong?.text ?? pending ?? shown;
          began.current = start;
          setText(start);
          setFocused(p.held ? "read" : "type");
          // Swap "1 h 30" for "1:30" and select it now, not after the next render: a render that
          // changes the value drops the selection, and what is typed next would be appended.
          const box = e.currentTarget;
          box.value = start;
          box.select();
        }}
        onBlur={() => {
          setFocused(false);
          void save();
        }}
        onChange={(e) => {
          setText(e.target.value);
          setFocused("type");
        }}
        onKeyDown={onKey}
      />
      {p.wrong && (
        <span id={whyId} className="tsgrid-why">
          {p.wrong.why}
        </span>
      )}
    </>
  );
}
