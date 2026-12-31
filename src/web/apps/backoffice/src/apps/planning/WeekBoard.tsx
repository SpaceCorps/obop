// Planning: the week plan, where the Shifts page opens (`#/planning/planning_shift`, and
// `?view=week`). A row per employee and an "Open shifts" row on top, a column per day of the week,
// the shifts in their cells; a click on an empty cell opens a new shift for that person and day, a
// click on a shift opens it. On a phone the week is a list by day. "Publish week" runs
// `planning_shift.publish` on each shift of the week that is not published yet, one call per shift,
// as an agent or the command line would (OR-4). The data: `planning_shift.search` for the week and
// `hr_employee.search` for the rows. When one of them fails, it says what is missing and offers to try
// again; a person who may not list employees gets the rows of the shifts, which is no failure.
import { useEffect, useMemo, useRef, useState } from "react";
import {
  Button,
  Dialog,
  IconButton,
  Notice,
  Segmented,
  compareText,
  fmt,
  inSentence,
  t,
  useI18n,
} from "@obop/ui";
import { search, type Row } from "../../api.ts";
import { useData } from "../../data.tsx";
import type { ModelPageProps } from "../../extensions.ts";
import { companyDay, formatDate, optionLabel } from "../../format.ts";
import { clockText } from "../../inputs/display.ts";
import { modelTitle } from "../../labels.ts";
import { useMedia } from "../../media.ts";
import { pluralTitle } from "../../nav.ts";
import { serverMessage } from "../../serverMessage.ts";
import {
  EMPLOYEE,
  NARROW,
  SHIFT,
  WEEK,
  rememberWeek,
  rememberedWeek,
  setNewShift,
} from "./links.ts";
import { addDays, mondayOf, weekDays } from "./week.ts";
import "./planning.css";

const str = (v: unknown) => (typeof v === "string" ? v : "");
/** A real calendar day written `YYYY-MM-DD`. */
const isDay = (v: string) =>
  /^\d{4}-\d{2}-\d{2}$/.test(v) && !Number.isNaN(Date.parse(`${v}T12:00:00Z`));
const OPEN_ROW = "";

/** What was read, how many there are on the server, and why it could not be read. */
type Read = { rows: Row[]; total: number; error?: string };
const NOBODY: Read = { rows: [], total: 0 };

export function WeekBoard(p: ModelPageProps) {
  const d = useData();
  const { locale } = useI18n();
  const narrow = useMedia(NARROW);
  const today = companyDay();
  // The week is in the address (`&week=` and its Monday), so a reload or a shared link opens the
  // same week; the week the person was planning also comes back after a shift is opened and closed.
  const asked = isDay(p.route.week) ? mondayOf(p.route.week) : null;
  const monday = asked ?? rememberedWeek() ?? mondayOf(today);
  const setMonday = (m: string) => {
    rememberWeek(m);
    p.go({ ...p.route, week: m }, { replace: true });
  };
  useEffect(() => {
    if (asked) rememberWeek(asked);
    else p.go({ ...p.route, week: monday }, { replace: true });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [asked]);
  /** The shifts the publish question was opened for. */
  const [asking, setAsking] = useState<Row[] | null>(null);
  const days = useMemo(() => weekDays(monday), [monday]);
  const [read, setRead] = useState<(Read & { of: string }) | null>(null);
  const [people, setPeople] = useState(NOBODY);
  const [peopleAsk, setPeopleAsk] = useState(0);
  const heading = useRef<HTMLHeadingElement>(null);
  const [publishing, setPublishing] = useState(false);
  const stateField = p.model.fields.find((f) => f.name === "state");
  const canCreate = p.model.can_create;
  const publishCmd = p.model.actions.find((c) => c.id === `${SHIFT}.publish`);
  // Shifts that were read for another week are not the ones asked for. `shifts` is null while they
  // load and when they could not be read: nothing is said about how many there are then.
  const week = read?.of === monday ? read : null;
  const shifts = week && week.error === undefined ? week.rows : null;
  /** The week has more shifts than were read: a day without one here may have one. */
  const more = !!shifts && week!.total > shifts.length;

  useEffect(() => {
    let live = true;
    setRead(null);
    void search(d.token, SHIFT, {
      filter: [
        { field: "work_date", op: "gte", value: days[0]! },
        { field: "work_date", op: "lte", value: days[6]! },
      ],
      order: [
        { field: "work_date", dir: "asc" },
        { field: "start_minute", dir: "asc" },
      ],
      limit: 2000,
    }).then((r) => {
      if (!live) return;
      setRead({ of: monday, ...("error" in r ? { ...NOBODY, error: r.error } : r) });
    });
    return () => {
      live = false;
    };
  }, [d.token, monday, days, d.mutations]);

  // The employees are read once, and with everything else as long as they could not be read.
  useEffect(() => {
    if (people.error !== undefined) setPeopleAsk(d.mutations);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [d.mutations]);
  useEffect(() => {
    // The server names the model only to a person who may list it.
    if (!d.models.has(EMPLOYEE)) {
      setPeople(NOBODY);
      return;
    }
    let live = true;
    void search(d.token, EMPLOYEE, {
      filter: [{ field: "state", op: "ne", value: "offboarded" }],
      limit: 500,
    }).then((r) => {
      if (!live) return;
      if (!("error" in r)) setPeople({ rows: r.rows, total: r.total });
      // The right was taken away since the page was opened: asking again never helps.
      else if (r.status === 403 || r.status === 404) setPeople(NOBODY);
      else setPeople((was) => ({ ...was, error: r.error }));
    });
    return () => {
      live = false;
    };
  }, [d.token, d.models, peopleAsk]);

  // Rows: the open shifts, then every employee who has not left, plus anyone with a shift this week
  // the employee search did not return (a person who left, or one the reader may not list).
  const rows = useMemo(() => {
    const named = new Map<string, string>();
    for (const e of people.rows) named.set(e.id, d.recordLabel(EMPLOYEE, e));
    for (const s of shifts ?? []) {
      const id = str(s.employee_id);
      if (id && !named.has(id)) named.set(id, d.refText(EMPLOYEE, id));
    }
    const list = [...named].sort((a, b) => compareText(a[1], b[1]));
    return [[OPEN_ROW, t("Open shifts")] as [string, string], ...list];
  }, [people, shifts, d, d.lang, locale]);

  const byCell = useMemo(() => {
    const m = new Map<string, Row[]>();
    for (const s of shifts ?? []) {
      const k = `${str(s.employee_id)}|${str(s.work_date)}`;
      const l = m.get(k);
      if (l) l.push(s);
      else m.set(k, [s]);
    }
    return m;
  }, [shifts]);

  const unpublished = (shifts ?? []).filter((s) => s.state === "open");
  const openCount = (shifts ?? []).filter((s) => !s.employee_id).length;
  // The week can be read again behind the question: until it is there, or when it can't be read, the
  // question stays about the shifts it was opened for.
  const toPublish = shifts ? unpublished : (asking ?? []);
  const empty = shifts?.length === 0;

  const employees = d.models.get(EMPLOYEE);
  const employeesTitle = employees ? pluralTitle(employees.model, employees.module.id) : "";
  // A phone lists the shifts only, so nobody is missing there without the employees.
  const missing = [
    ...(week?.error !== undefined ? [[pluralTitle(p.model, p.app.id), week.error] as const] : []),
    ...(people.error !== undefined && !narrow ? [[employeesTitle, people.error] as const] : []),
  ];
  const tryAgain = () => {
    // The button that was pressed goes away.
    heading.current?.focus();
    d.refreshAll();
  };

  const openShift = (s: Row) => p.go({ app: p.app.id, model: SHIFT, id: s.id, full: "1" });
  const newShift = (employee: string, day: string) => {
    setNewShift({ work_date: day, ...(employee ? { employee_id: employee } : {}) });
    p.go({ app: p.app.id, model: SHIFT, id: "new", full: "1" });
  };

  const publishWeek = async () => {
    setAsking(null);
    const todo = toPublish;
    if (!todo.length) return;
    setPublishing(true);
    let done = 0;
    let failed = "";
    try {
      for (const s of todo) {
        const r = await d.run(`${SHIFT}.publish`, { id: s.id });
        if (r.kind === "ok" || r.kind === "approval") done++;
        else failed ||= r.message;
      }
    } finally {
      setPublishing(false);
    }
    if (failed)
      d.notify(
        t("Published {done} of {count}. {reason}", {
          done,
          count: todo.length,
          reason: serverMessage(failed),
        }),
        "error",
      );
    else
      d.notify(
        t("{count, plural, one {# shift} other {# shifts}} published", { count: done }),
        "ok",
      );
  };

  const chip = (s: Row) => {
    const state = str(s.state);
    const who = str(s.employee_id);
    return (
      <button
        type="button"
        key={s.id}
        className={`pl-shift pl-${state || "open"}`}
        onClick={() => openShift(s)}
        title={optionLabel(state, stateField)}
      >
        <span className="pl-shift-time">
          {clockText(s.start_minute)}–{clockText(s.end_minute)}
        </span>
        <span className="pl-shift-name">{str(s.name)}</span>
        {narrow && (
          <span className="pl-shift-who">{who ? d.refText(EMPLOYEE, who) : t("Open shift")}</span>
        )}
        <span className="pl-shift-state">{optionLabel(state, stateField)}</span>
      </button>
    );
  };

  const weekLabel = `${formatDate(days[0])} – ${formatDate(days[6])}`;
  const dayName = (day: string, style: "short" | "long") =>
    fmt.dateOf(new Date(`${day}T12:00:00`), { weekday: style });
  const dayNum = (day: string) =>
    fmt.dateOf(new Date(`${day}T12:00:00`), { day: "numeric", month: "short" });
  /** The whole day, for a screen reader: the column heads abbreviate it. */
  const dayLong = (day: string) =>
    fmt.dateOf(new Date(`${day}T12:00:00`), { weekday: "long", day: "numeric", month: "long" });

  return (
    <section className="main panel overview pl-week" aria-labelledby="pl-week-title">
      <div className="content">
        <header className="pl-head">
          <div className="pl-title">
            <h1 id="pl-week-title" ref={heading} tabIndex={-1}>
              {t("Week plan")}
            </h1>
            {week?.error === undefined && (
              <p className="hint">
                {shifts === null
                  ? t("Loading")
                  : more
                    ? t("Showing the first {shown} of {total} records in this period.", {
                        shown: shifts.length,
                        total: week!.total,
                      })
                    : t(
                        "{count, plural, one {# shift} other {# shifts}} · {open} open · {draft} not published",
                        { count: shifts.length, open: openCount, draft: unpublished.length },
                      )}
              </p>
            )}
          </div>
          <Segmented
            label={t("View")}
            value="week"
            onChange={(v) => p.go({ app: p.app.id, model: SHIFT, view: v })}
            options={[
              { value: "week", label: t("Week"), icon: "columns" },
              { value: "calendar", label: t("Calendar"), icon: "calendar" },
              { value: "list", label: t("List"), icon: "list" },
            ]}
            iconOnlyNarrow
          />
        </header>
        <div className="pl-bar">
          <div className="pl-nav">
            <IconButton
              icon="chevron-left"
              label={t("Previous week")}
              onClick={() => setMonday(addDays(monday, -7))}
            />
            <Button variant="ghost" onClick={() => setMonday(mondayOf(today))}>
              {t("This week")}
            </Button>
            <IconButton
              icon="chevron-right"
              label={t("Next week")}
              onClick={() => setMonday(addDays(monday, 7))}
            />
            <span className="pl-range">{weekLabel}</span>
          </div>
          {canCreate && (
            <Button
              // One primary action per view: publishing while something waits for it.
              variant={publishCmd && unpublished.length ? "secondary" : "primary"}
              icon="plus"
              onClick={() => newShift("", days.includes(today) ? today : days[0]!)}
            >
              {t("New {model}", { model: inSentence(modelTitle(p.model, p.app.id)) })}
            </Button>
          )}
          {publishCmd && (
            <Button
              variant={unpublished.length || !canCreate ? "primary" : "secondary"}
              icon="check"
              loading={publishing}
              disabled={!unpublished.length || publishing}
              onClick={() => setAsking(unpublished)}
            >
              {/* Each publish reloads the week: "published" is only said of a whole week that is loaded. */}
              {!shifts?.length || publishing || (more && !unpublished.length)
                ? t("Publish week")
                : unpublished.length
                  ? t("Publish week ({count})", { count: unpublished.length })
                  : t("Week published")}
            </Button>
          )}
        </div>
        {missing.length > 0 && (
          <Notice
            tone="danger"
            title={t("Could not load records")}
            action={<Button onClick={tryAgain}>{t("Try again")}</Button>}
          >
            {missing.map(([what, why]) => (
              <span key={what} className="pl-missing">
                {t("{label}: {value}", { label: what, value: serverMessage(why) })}
              </span>
            ))}
          </Notice>
        )}
        {!narrow && week?.error === undefined && people.total > people.rows.length && (
          <p className="hint">
            {t("{label}: {value}", {
              label: employeesTitle,
              value: t("Showing {shown} of {total}.", {
                shown: people.rows.length,
                total: people.total,
              }),
            })}
          </p>
        )}
        {empty && !narrow && canCreate && (
          <p className="hint">
            {t("No shifts this week yet. Click a cell to add one for that person and day.")}
          </p>
        )}
        {asking && (
          <Dialog
            role="alertdialog"
            size="sm"
            title={t("Publish week")}
            className="confirm"
            describedBy="pl-publish-msg"
            onClose={() => setAsking(null)}
            footer={
              <>
                <Button data-autofocus onClick={() => setAsking(null)}>
                  {t("Cancel")}
                </Button>
                <Button variant="primary" onClick={() => void publishWeek()}>
                  {t("Publish")}
                </Button>
              </>
            }
          >
            <p id="pl-publish-msg" className="confirm-msg">
              {t(
                "Publish {count, plural, one {# shift} other {# shifts}} of this week? The employees see them and can confirm.",
                { count: toPublish.length },
              )}
            </p>
          </Dialog>
        )}

        {/* Without the shifts every cell and day would look free, and invite to plan somebody twice. */}
        {week?.error !== undefined ? null : narrow ? (
          <ol className="pl-days">
            {days.map((day) => {
              const list = (shifts ?? []).filter((s) => s.work_date === day);
              return (
                <li key={day} className={day === today ? "is-today" : undefined}>
                  <div className="pl-day-head">
                    <h2>
                      {dayName(day, "long")} <span className="hint">{dayNum(day)}</span>
                    </h2>
                    {canCreate && (
                      <IconButton
                        icon="plus"
                        label={t("Add a shift on {day}", { day: formatDate(day) })}
                        onClick={() => newShift("", day)}
                      />
                    )}
                  </div>
                  {list.length ? (
                    <div className="pl-day-list">{list.map(chip)}</div>
                  ) : (
                    shifts && !more && <p className="hint pl-none">{t("No shifts")}</p>
                  )}
                </li>
              );
            })}
          </ol>
        ) : (
          <div className="pl-scroll" role="region" aria-label={weekLabel} tabIndex={0}>
            <table className={empty ? "pl-grid pl-empty" : "pl-grid"} aria-busy={shifts === null}>
              <thead>
                <tr>
                  <th scope="col" className="pl-who">
                    {t("Employee")}
                  </th>
                  {days.map((day) => (
                    <th
                      key={day}
                      scope="col"
                      className={day === today ? "is-today" : undefined}
                      aria-label={dayLong(day)}
                    >
                      <span className="pl-dname">{dayName(day, "short")}</span>
                      <span className="pl-dnum">{dayNum(day)}</span>
                    </th>
                  ))}
                </tr>
              </thead>
              <tbody>
                {rows.map(([id, name]) => (
                  <tr key={id || "open"} className={id ? undefined : "pl-open-row"}>
                    <th scope="row" className="pl-who">
                      {name}
                    </th>
                    {days.map((day) => {
                      const list = byCell.get(`${id}|${day}`) ?? [];
                      return (
                        <td key={day} className={day === today ? "is-today" : undefined}>
                          <div className="pl-cell">
                            {list.map(chip)}
                            {canCreate && (
                              <button
                                type="button"
                                className="pl-add"
                                aria-label={
                                  id
                                    ? t("Add a shift for {name} on {day}", {
                                        name,
                                        day: formatDate(day),
                                      })
                                    : t("Add a shift on {day}", { day: formatDate(day) })
                                }
                                onClick={() => newShift(id, day)}
                              >
                                +
                              </button>
                            )}
                          </div>
                        </td>
                      );
                    })}
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </div>
    </section>
  );
}

export const isWeekView = (view: string) => view === "" || view === WEEK;
