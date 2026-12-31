import { useEffect, useMemo, useRef, useState } from "react";
import { Button, firstDayOfWeek, fmt, inSentence, Notice, t } from "@obop/ui";
import { LOAD_LIMIT, getTime, search, type Row, type ServerFilter } from "../api.ts";
import { dayInZone, fromZonedInput } from "../instants.ts";
import { matches, PHONE_QUERY, useMedia } from "../media.ts";
import { useData } from "../data.tsx";
import { companyDay, isoDate, optionLabel } from "../format.ts";
import { fieldTitle } from "../labels.ts";
import { lockOf } from "../recordLayout.ts";
import { fillTemplate, stateFieldOf, toneClassOf, toneOf } from "../presentation.ts";
import { serverMessage } from "../serverMessage.ts";
import { EmptyState, Icon } from "../ui.tsx";
import { cardTitle, usePresentCtx } from "./BoardCard.tsx";
import { boardLayout } from "./board.ts";
import {
  addDaysIso,
  calendarSpec,
  dateFields,
  defaultStart,
  eventOf,
  clockOf,
  isGone,
  isOver,
  movable,
  movePatch,
  newOnDay,
  timed,
  weekSegments,
  type CalEvent,
  type CalSpec,
} from "./calendarModel.ts";
import { TimeGrid } from "./TimeGrid.tsx";
import type { ViewProps } from "./types.ts";

export { dateFields } from "./calendarModel.ts";

/** First day of the week containing `d` (Monday in most of Europe, Sunday in the US): from the format locale. */
function weekStart(d: Date): Date {
  const x = new Date(d.getFullYear(), d.getMonth(), d.getDate());
  const first = firstDayOfWeek() % 7; // 0 = Sunday ... 6 = Saturday
  x.setDate(x.getDate() - ((x.getDay() - first + 7) % 7));
  return x;
}
const addDays = (d: Date, n: number) => new Date(d.getFullYear(), d.getMonth(), d.getDate() + n);
/** The local date of a `YYYY-MM-DD` day, for the calendar's arithmetic. */
const dateOfDay = (day: string) =>
  new Date(Number(day.slice(0, 4)), Number(day.slice(5, 7)) - 1, Number(day.slice(8, 10)));

/** Bars a day of the month shows before "+n more". */
const LANES = 3;

/** How long nothing is said of a wait, in ms: most answers come sooner, and a sign would only flicker. */
const QUIET = 300;

/** An answer and what it is the answer to: the search, and the first and the last day. */
type Fetched = {
  search: string;
  from: string;
  to: string;
  rows: Row[];
  /** Records in the visible range, which may be more than `rows` (the load limit). */
  inRange: number;
  undated: number;
  error?: string;
  /** Why the records that started before the range are not among `rows`, when they should be. */
  missing?: string;
};
const NOTHING: Fetched = { search: "", from: "", to: "", rows: [], inRange: 0, undated: 0 };

/**
 * The records of the visible days from the server (D4): the search narrowed to the records that
 * start in the range and, for a range of days (leave, a trip), those that started before it and end
 * in it or after it; plus how many records have no date at all. Asks again when the person moves to
 * another month or after any write. When only the earlier ones fail, the others are kept: they are
 * right, and `missing` says that they are not all. A failed count of the records without a date is
 * not said: no day shown is wrong without it.
 *
 * What is said belongs to the days it was read for: `ready` tells whether all records of these days
 * are here, and `slow` that they are not and that the wait is worth a sign.
 */
function useVisibleRecords(p: ViewProps, spec: CalSpec, from: string, to: string) {
  const d = useData();
  const server = p.server;
  const [st, setSt] = useState(NOTHING);
  const [attempt, setAttempt] = useState(0);
  const field = spec.start.name;
  const end = spec.end?.name;
  const asked = JSON.stringify([p.model.name, server?.filter, field, end]);
  const isFor = (s: Fetched) => s.search === asked && s.from === from && s.to === to;
  useEffect(() => {
    if (!server) return;
    let live = true;
    // The failure of other days is over: coming back to them asks again.
    setSt((s) => (s.error !== undefined && !isFor(s) ? NOTHING : s));
    const base = server.filter;
    // An instant is compared with the instants that begin the first day and end the last one on
    // the instance's clock.
    const instant = spec.start.kind === "datetime";
    const at = (day: string) => {
      const r = fromZonedInput(`${day} 00:00`, getTime().zone);
      return "value" in r ? r.value : day;
    };
    const low = instant ? at(from) : from;
    const starting: ServerFilter[] = [
      ...base,
      { field, op: "gte", value: low },
      instant ? { field, op: "lt", value: at(addDaysIso(to, 1)) } : { field, op: "lte", value: to },
    ];
    const spanning: ServerFilter[] | null = end
      ? [...base, { field, op: "lt", value: low }, { field: end, op: "gte", value: low }]
      : null;
    void Promise.all([
      search(d.token, p.model.name, {
        filter: starting,
        order: [{ field, dir: "asc" }],
        limit: LOAD_LIMIT,
      }),
      spanning
        ? search(d.token, p.model.name, { filter: spanning, limit: LOAD_LIMIT })
        : Promise.resolve(null),
      search(d.token, p.model.name, {
        filter: [...base, { field, op: "is_null", value: true }],
        limit: 1,
      }),
    ]).then(([inRange, before, undated]) => {
      if (!live) return;
      if ("error" in inRange) {
        setSt({ ...NOTHING, search: asked, from, to, error: inRange.error });
        return;
      }
      const missing = before && "error" in before ? before.error : undefined;
      const extra = before && !("error" in before) ? before.rows : [];
      const seen = new Set(inRange.rows.map((r) => r.id));
      setSt({
        search: asked,
        from,
        to,
        rows: [...extra.filter((r) => !seen.has(r.id)), ...inRange.rows],
        inRange: inRange.total + (before && !("error" in before) ? before.total : 0),
        undated: "error" in undated ? 0 : undated.total,
        missing,
      });
    });
    return () => {
      live = false;
    };
    // asked stands for the model, search and date fields
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [asked, from, to, d.token, d.mutations, attempt]);

  const same = isFor(st);
  // The whole answer for a month has the records of its weeks too.
  const within = st.search === asked && st.from <= from && to <= st.to;
  const whole = st.missing === undefined && st.inRange <= st.rows.length;
  const ready = !server || (st.error === undefined && (same || (within && whole)));
  const error = same ? st.error : undefined;
  const waiting = !ready && error === undefined;
  const [late, setLate] = useState(false);
  useEffect(() => {
    if (!waiting) return;
    const id = setTimeout(() => setLate(true), QUIET);
    return () => {
      clearTimeout(id);
      setLate(false);
    };
  }, [waiting]);
  const slow = waiting && late;
  return {
    ready,
    slow,
    error,
    // The records of another search stay for the moment that a quick answer takes.
    rows: st.search === asked || !slow ? st.rows : NOTHING.rows,
    inRange: same ? st.inRange : 0,
    undated: st.search === asked ? st.undated : 0,
    missing: same ? st.missing : undefined,
    retry: () => {
      setSt((s) => (s.error === undefined ? s : NOTHING));
      setAttempt((n) => n + 1);
    },
  };
}

/**
 * The calendar: a month of week rows, where a range of days is one bar across them, and a week,
 * which is a time grid for records with times of day (appointments, shifts, jobs) and a list of
 * days otherwise and on a phone. Events are named like their cards and coloured by their status;
 * records that are cancelled, refused or discarded are hidden until the person shows them. The week
 * starts on the region's first day.
 */
export function CalendarView(p: ViewProps) {
  const d = useData();
  const { model } = p;
  const ctx = usePresentCtx(d.models.get(model.name)?.module.id);
  const dfs = dateFields(p.fields);
  const [fname, setFname] = useState(() => defaultStart(model, p.fields)?.name ?? "");
  const spec = calendarSpec(model, p.fields, fname)!;
  const df = spec.start;
  const phone = useMedia(PHONE_QUERY);
  const [mode, setMode] = useState<"month" | "week">(() =>
    matches(PHONE_QUERY) || timed(calendarSpec(model, p.fields)) ? "week" : "month",
  );
  // Dates and minutes of day follow the company's clock (D127); a date and time is shown in the
  // instance's zone, so its today and now are too (U184).
  const instance = getTime().zone;
  const zone = df.kind === "datetime" ? instance : null;
  const today = zone ? dayInZone(new Date().toISOString(), zone) : companyDay();
  // The zone of the times shown, named when it is not this device's.
  const named = zone ?? (instance === "UTC" ? null : instance);
  const otherZone =
    timed(spec) && named !== Intl.DateTimeFormat().resolvedOptions().timeZone ? named : null;
  const [cursor, setCursor] = useState(() => dateOfDay(today));
  const [showGone, setShowGone] = useState(false);
  const layout = useMemo(() => boardLayout(model, p.fields), [model, p.fields]);

  const start =
    mode === "month"
      ? weekStart(new Date(cursor.getFullYear(), cursor.getMonth(), 1))
      : weekStart(cursor);
  const days = Array.from({ length: mode === "month" ? 42 : 7 }, (_, i) => addDays(start, i));
  const isoDays = days.map(isoDate);
  const visible = useVisibleRecords(p, spec, isoDays[0]!, isoDays[isoDays.length - 1]!);
  const { ready, slow, missing } = visible;
  // A moved event stays where it was dropped until the next answer of the server has it.
  const [moved, setMoved] = useState<Record<string, Record<string, unknown>>>({});
  const loadedRows = p.server ? visible.rows : p.rows;
  useEffect(() => setMoved({}), [loadedRows]);
  const rows = useMemo(
    () =>
      Object.keys(moved).length
        ? loadedRows.map((r) => (moved[r.id] ? { ...r, ...moved[r.id] } : r))
        : loadedRows,
    [loadedRows, moved],
  );

  const events = useMemo(
    () => rows.map((r) => eventOf(spec, r, getTime().zone)).filter((e): e is CalEvent => !!e),
    // spec is rebuilt each render from stable inputs
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [rows, df.name, spec.end?.name, spec.startMinute?.name, spec.endMinute?.name],
  );
  const inView = events.filter(
    (e) => e.end >= isoDays[0]! && e.start <= isoDays[isoDays.length - 1]!,
  );
  const gone = inView.filter((e) => isGone(model, e.row));
  const goneCount = gone.length;
  const goneSaid = ready ? goneCount : "…";
  // What the box brings back, in words, when it is not only what was cancelled (D19).
  const stateField = stateFieldOf(model);
  const goneStates = stateField
    ? [...new Set(gone.map((e) => String(e.row[stateField.name])))].sort(
        (a, b) => (stateField.options?.indexOf(a) ?? 0) - (stateField.options?.indexOf(b) ?? 0),
      )
    : [];
  const shown = showGone ? events : events.filter((e) => !isGone(model, e.row));
  const undated = p.server ? visible.undated : p.rows.length - events.length;

  const label = (e: CalEvent) => cardTitle(model, e.row, layout, ctx);
  // The package's line under a title ("Bay 2 · Jonas Weber"): who comes and where.
  const second = (e: CalEvent) =>
    model.ui?.subtitle ? (fillTemplate(model, e.row, model.ui.subtitle, ctx) ?? "") : "";
  // A record that is over (held, done, not happening) is dimmed.
  const over = (e: CalEvent) => isOver(model, e.row);

  // A colour field without options of its own gives each value a tint; a state keeps its tone. A
  // record (a resource, a person) takes it from its place among the records of its model, in the
  // order they were made (ids are time-ordered), so it keeps its colour week after week (D11). The
  // legend names the values in view.
  const color = spec.color;
  const colorOf = (e: CalEvent) => String((color && e.row[color.name]) ?? "");
  const colorName = (v: string) =>
    color?.kind === "ref" && color.to
      ? d.refText(color.to, v)
      : color?.options
        ? optionLabel(v, color)
        : v;
  const values = color
    ? [
        ...new Set(
          shown
            .filter((e) => e.end >= isoDays[0]! && e.start <= isoDays[isoDays.length - 1]!)
            .map(colorOf)
            .filter(Boolean),
        ),
      ].sort((a, b) => colorName(a).localeCompare(colorName(b)))
    : [];
  const made =
    color?.kind === "ref" && color.to
      ? d.store
          .peek(color.to)
          ?.map((r) => r.id)
          .sort()
      : undefined;
  const toneFor = (v: string) => {
    if (!color) return "t-accent";
    if (color.options?.length || toneOf(color, v, model)) return toneClassOf(color, v, model);
    if (!v) return "t-neutral";
    const at = made?.indexOf(v) ?? -1;
    // Not among the records read (a text, a long list): the tint the value has elsewhere.
    return at >= 0 ? `t-${(at % 6) + 1}` : toneClassOf(color, v, model);
  };
  const tone = (e: CalEvent) => toneFor(colorOf(e));
  const text = (e: CalEvent, head = true) => {
    if (e.startMin === undefined || !head) return label(e);
    // A night over midnight says when it ends as well.
    const night = e.end > e.start ? `–${clockOf(e.endMin!)}` : "";
    return `${clockOf(e.startMin)}${night} ${label(e)}`;
  };

  // A week over New Year names both years (D10).
  const fromYear = days[0]!.getFullYear() !== days[6]!.getFullYear() ? "numeric" : undefined;
  const heading =
    mode === "month"
      ? fmt.dateOf(cursor, { month: "long", year: "numeric" })
      : t("{from} – {to}", {
          from: fmt.dateOf(days[0]!, { day: "numeric", month: "short", year: fromYear }),
          to: fmt.dateOf(days[6]!, { day: "numeric", month: "short", year: "numeric" }),
        });
  const step = (dir: number) =>
    setCursor(
      mode === "month"
        ? new Date(cursor.getFullYear(), cursor.getMonth() + dir, 1)
        : addDays(cursor, 7 * dir),
    );

  // Until its records are here a day may not be free: nothing is made or moved there.
  const canMake = p.canCreate && ready;
  const create = (day: string) => p.newWith(newOnDay(spec, day, getTime().zone));
  const wait = slow && (
    <span className="cal-wait sk-row" aria-hidden="true">
      <span />
    </span>
  );
  // The day of a phone month that was tapped: its week opens and it is brought into view.
  const [jump, setJump] = useState("");
  const box = useRef<HTMLDivElement>(null);
  const head = useRef<HTMLHeadingElement>(null);
  useEffect(() => {
    if (!jump || mode !== "week" || !ready) return;
    box.current?.querySelector(`[data-day="${jump}"]`)?.scrollIntoView?.({ block: "nearest" });
    setJump("");
  }, [jump, mode, ready]);
  // A phone lists a week from its first day, so today can be far below. Once the records of the
  // week that holds today are there, the list is brought to today, once for each week shown.
  const week = phone && mode === "week" ? isoDays[0]! : "";
  const settled = useRef("");
  const tapped = isoDays.includes(jump);
  useEffect(() => {
    if (!week || settled.current === week) return;
    settled.current = "";
    if (!ready) return;
    settled.current = week;
    // A tapped day is brought into view instead, and the first day is at the top already. What says
    // that records are missing is at the top too, and would cover today.
    if (tapped || week === today || missing) return;
    box.current?.querySelector(`[data-day="${today}"]`)?.scrollIntoView?.({ block: "start" });
  }, [week, ready, tapped, today, missing]);
  const canMove = p.canUpdate && movable(spec);
  // A drag writes these fields; a frozen record that keeps any of them is not dragged (U187).
  const dragged = [spec.start, spec.startMinute, spec.endMinute, spec.duration].flatMap((f) =>
    f ? [f.name] : [],
  );
  const locked = (e: CalEvent) => {
    const lock = lockOf(model, e.row);
    return !!lock && !dragged.every((name) => lock.mutable.has(name));
  };
  /** Writes a move, showing it at once; false when the server refused it. */
  const move = async (id: string, patch: Record<string, unknown>) => {
    setMoved((m) => ({ ...m, [id]: patch }));
    const err = await p.update(id, patch);
    if (!err) return true;
    setMoved((m) => {
      const rest = { ...m };
      delete rest[id];
      return rest;
    });
    d.notify(err(), "error");
    return false;
  };
  /** A dragged event is saved and said, with a way back. */
  const drop = async (e: CalEvent, day: string, s: number, end: number) => {
    const patch = movePatch(spec, day, s, end);
    const before = Object.fromEntries(Object.keys(patch).map((k) => [k, e.row[k] ?? null]));
    if (!(await move(e.row.id, patch))) return;
    const range = `${clockOf(s)}–${clockOf(end)}`;
    const time =
      day === e.start
        ? range
        : `${fmt.dateOf(dateOfDay(day), { weekday: "short", day: "numeric", month: "short" })}, ${range}`;
    const said =
      day === e.start && s === e.startMin
        ? t("Changed to {time}", { time })
        : t("Moved to {time}", { time });
    d.notify(said, "ok", {
      action: { label: t("Undo"), onClick: () => void move(e.row.id, before) },
    });
  };
  const full = (e: CalEvent) => [text(e), second(e)].filter(Boolean).join(" · ");
  const chip = (
    e: CalEvent,
    extra = "",
    style?: Record<string, string | number>,
    head = true,
    two = "",
  ) => (
    <button
      key={e.row.id}
      className={`cal-ev ${tone(e)}${e.row.id === p.selectedId ? " sel" : ""}${over(e) ? " done" : ""}${extra}`}
      style={style}
      onClick={() => p.onOpen(e.row.id)}
      title={full(e)}
      aria-label={second(e) ? full(e) : undefined}
    >
      <span className="evdot" aria-hidden="true" />
      {two ? (
        <span className="evstack">
          <span className="evt">{text(e, head)}</span>
          <span className="ev2">{two}</span>
        </span>
      ) : (
        <span className="evt">{text(e, head)}</span>
      )}
    </button>
  );

  const tryAgain = () => {
    // The button that was pressed goes away.
    head.current?.focus();
    visible.retry();
  };

  const month = () => (
    // Up to tablet width only this box scrolls sideways, not the bar above it (calendar.css).
    <div className="cal-scroll">
      <div
        className={`monthgrid${phone ? " compact" : ""}`}
        role="grid"
        aria-label={heading}
        aria-busy={!ready || undefined}
        style={{ gridTemplateRows: `auto repeat(6, minmax(5.75rem, 1fr))` }}
      >
        <div role="row" className="dayhead-row">
          {days.slice(0, 7).map((day) => (
            <div key={day.getDay()} role="columnheader" className="dayhead">
              {fmt.dateOf(day, { weekday: "short" })}
            </div>
          ))}
        </div>
        {Array.from({ length: 6 }, (_, w) => {
          const segs = weekSegments(shown, isoDays[w * 7]!);
          return (
            <div role="row" className="weekrow" key={w}>
              {days.slice(w * 7, w * 7 + 7).map((day, c) => {
                const iso = isoDays[w * 7 + c]!;
                const here = segs.filter((s) => s.from <= c && c <= s.to);
                const lanes = Math.min(LANES, Math.max(0, ...here.map((s) => s.lane + 1)));
                const hidden = here.filter((s) => s.lane >= LANES).length;
                const out = day.getMonth() !== cursor.getMonth();
                // A phone has no room for bars: the day, a dot for each of its records, and it opens.
                if (phone) {
                  const evs = shown.filter((e) => e.start <= iso && iso <= e.end);
                  return (
                    <div
                      role="gridcell"
                      key={iso}
                      className={`daycell${out ? " out" : ""}${iso === today ? " today" : ""}`}
                    >
                      <button
                        type="button"
                        className="daybtn"
                        aria-label={
                          fmt.dateOf(day, { dateStyle: "full" }) +
                          (ready
                            ? `, ${t("{count, plural, one {# record} other {# records}}", { count: evs.length })}`
                            : "")
                        }
                        onClick={() => {
                          setCursor(day);
                          setMode("week");
                          setJump(iso);
                        }}
                      >
                        <span className="daynum">{day.getDate()}</span>
                        <span className="daydots" aria-hidden="true">
                          {evs.slice(0, 3).map((e) => (
                            <span key={e.row.id} className={`evdot ${tone(e)}`} />
                          ))}
                          {wait}
                          {evs.length > 3 && ready && (
                            <span className="daycount">{evs.length}</span>
                          )}
                        </span>
                      </button>
                    </div>
                  );
                }
                return (
                  <div
                    role="gridcell"
                    key={iso}
                    className={`daycell${out ? " out" : ""}${iso === today ? " today" : ""}`}
                    aria-label={fmt.dateOf(day, { dateStyle: "full" })}
                  >
                    <button
                      className="daynum"
                      onClick={() => create(iso)}
                      disabled={!canMake}
                      aria-label={
                        p.canCreate
                          ? t("New record on {date}", {
                              date: fmt.dateOf(day, { dateStyle: "full" }),
                            })
                          : fmt.dateOf(day, { dateStyle: "full" })
                      }
                    >
                      {day.getDate()}
                    </button>
                    {Array.from({ length: lanes }, (_, lane) => {
                      const s = here.find((x) => x.lane === lane);
                      if (!s) return <span key={`g${lane}`} className="cal-gap" />;
                      // A bar is drawn once, in its first day of the week, across the days it lasts.
                      if (s.from !== c) return <span key={`g${lane}`} className="cal-gap" />;
                      const span = s.to - s.from + 1;
                      return chip(
                        s.ev,
                        `${span > 1 ? " span" : ""}${s.head ? "" : " cont-start"}${s.tail ? "" : " cont-end"}`,
                        span > 1 ? { "--span": span } : undefined,
                        s.head,
                      );
                    })}
                    {wait}
                    {hidden > 0 && ready && (
                      <button
                        className="more"
                        onClick={() => {
                          setCursor(day);
                          setMode("week");
                        }}
                      >
                        {t("+{count} more", { count: hidden })}
                      </button>
                    )}
                  </div>
                );
              })}
            </div>
          );
        })}
      </div>
    </div>
  );

  const agenda = () => (
    <ul className="weeklist" aria-busy={!ready || undefined}>
      {days.map((day, i) => {
        const iso = isoDays[i]!;
        // All-day first, then by the clock; a night that began the day before is on from midnight.
        const at = (e: CalEvent) =>
          e.startMin === undefined ? -1 : e.start < iso ? 0 : e.startMin;
        const evs = shown
          .filter((e) => e.start <= iso && iso <= e.end)
          .sort((a, b) => at(a) - at(b));
        return (
          <li key={iso} data-day={iso} className={iso === today ? "today" : ""}>
            <div className="wk-day">
              <strong>{fmt.dateOf(day, { weekday: "short" })}</strong>
              <span>{fmt.dateOf(day, { day: "numeric", month: "short" })}</span>
            </div>
            <div className="wk-evs">
              {evs.map((e) =>
                chip(e, e.start < iso ? " cont-start" : "", undefined, true, second(e)),
              )}
              {wait}
              {evs.length === 0 && ready && missing === undefined && (
                <span className="dim">{t("Nothing planned")}</span>
              )}
            </div>
            {p.canCreate && (
              <button
                className="icon-btn"
                aria-label={t("New record on {date}", { date: fmt.date(iso) })}
                disabled={!ready}
                onClick={() => create(iso)}
              >
                <Icon name="plus" size={14} />
              </button>
            )}
          </li>
        );
      })}
    </ul>
  );

  const grid = () => (
    <TimeGrid
      zone={zone}
      days={isoDays}
      events={shown}
      today={today}
      busy={!ready}
      wait={wait}
      selectedId={p.selectedId}
      label={label}
      tone={tone}
      second={second}
      over={over}
      onOpen={p.onOpen}
      onMove={canMove && ready ? (e, day, s, end) => void drop(e, day, s, end) : undefined}
      locked={locked}
      onCreate={
        canMake
          ? (day, s, end) => p.newWith(movePatch(spec, day, s, end, getTime().zone))
          : undefined
      }
    />
  );

  return (
    <div ref={box} className="calendar">
      <div className="viewbar">
        <div className="calnav" role="group" aria-label={t("Navigate")}>
          <button className="icon-btn" aria-label={t("Previous")} onClick={() => step(-1)}>
            <Icon name="chevron-left" size={16} />
          </button>
          <button className="btn small" onClick={() => setCursor(dateOfDay(today))}>
            {t("Today")}
          </button>
          <button className="icon-btn" aria-label={t("Next")} onClick={() => step(1)}>
            <Icon name="chevron-right" size={16} />
          </button>
        </div>
        <h2 className="calhead" aria-live="polite" ref={head} tabIndex={-1}>
          {heading}
        </h2>
        <span className="sr-only" role="status">
          {slow && t("Loading")}
        </span>
        {otherZone && <span className="hint">{t("Times in {zone}.", { zone: otherZone })}</span>}
        <span className="grow" />
        {((ready && goneCount > 0) || showGone) && (
          <label className="check cal-gone">
            <input
              type="checkbox"
              checked={showGone}
              onChange={(e) => setShowGone(e.target.checked)}
            />
            <span>
              {goneStates.every((s) => /^cancell?ed$/i.test(s))
                ? t("Show cancelled ({count})", { count: goneSaid })
                : t("Show {states} ({count})", {
                    states: fmt.list(goneStates.map((s) => inSentence(optionLabel(s, stateField)))),
                    count: goneSaid,
                  })}
            </span>
          </label>
        )}
        {dfs.length > 1 && (
          <label className="inline-field">
            <span>{t("Date")}</span>
            <select value={df.name} onChange={(e) => setFname(e.target.value)}>
              {dfs.map((f) => (
                <option key={f.name} value={f.name}>
                  {fieldTitle(f)}
                </option>
              ))}
            </select>
          </label>
        )}
        <div className="switcher" role="group" aria-label={t("Calendar scale")}>
          {(["month", "week"] as const).map((m) => (
            <button key={m} aria-pressed={mode === m} onClick={() => setMode(m)}>
              {m === "month" ? t("Month") : t("Week")}
            </button>
          ))}
        </div>
      </div>
      {missing !== undefined && (
        <Notice
          tone="danger"
          title={t("Could not load records")}
          action={<Button onClick={tryAgain}>{t("Try again")}</Button>}
        >
          {serverMessage(missing)}
        </Notice>
      )}
      {values.length > 0 && (
        <ul className="cal-legend" aria-label={fieldTitle(color!)}>
          {values.map((v) => (
            <li key={v} className={toneFor(v)}>
              <span className="evdot" aria-hidden="true" />
              {colorName(v)}
            </li>
          ))}
        </ul>
      )}
      {/* No days beside a failure: an empty one would look free. */}
      {visible.error !== undefined ? (
        <div className="cal-failed" role="alert">
          <EmptyState
            title={t("Could not load the calendar")}
            hint={serverMessage(visible.error)}
            action={{ label: t("Try again"), onClick: tryAgain }}
          />
        </div>
      ) : mode === "month" ? (
        month()
      ) : timed(spec) && !phone ? (
        grid()
      ) : (
        agenda()
      )}
      {p.server && visible.inRange > rows.length && (
        <p className="hint pad" role="status">
          {t("Showing the first {shown} of {total} records in this period.", {
            shown: rows.length,
            total: visible.inRange,
          })}
        </p>
      )}
      {undated > 0 && (
        <p className="hint pad">
          {t(
            "{count, plural, one {# record has no {field} and is not shown.} other {# records have no {field} and are not shown.}}",
            { count: undated, field: inSentence(fieldTitle(df)) },
          )}
        </p>
      )}
    </div>
  );
}
