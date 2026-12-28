// The top of a project (plan 3.5, Projects): how far it is (the share of tasks done, the time
// estimated and spent, the deadline), its milestones as a strip in date order, and its open tasks as a
// checklist. Ticking a task runs the action that moves it to done from where it is
// (`projects_task.complete` from doing, `complete_now` from todo); "Add a task" runs
// `projects_task.create` with the project filled in. Nothing here is not a command (OR-4).
import { useEffect, useRef, useState, type FormEvent } from "react";
import { fmt, t } from "@obop/ui";
import { notifySent } from "../../approvals/sent.ts";
import {
  aggregate,
  search,
  type Command,
  type FieldMeta,
  type ModelMeta,
  type Row,
} from "../../api.ts";
import type { RecordExtProps } from "../../extensions.ts";
import { useData } from "../../data.tsx";
import { getTime } from "../../api.ts";
import { todayIn } from "../../filters.ts";
import { durationText } from "../../inputs/display.ts";
import { seesOthers } from "../../views/gridModel.ts";
import { PercentBar } from "../../inputs/UnitInputs.tsx";
import { encodeState } from "../../query.ts";
import { serverMessage } from "../../serverMessage.ts";
import { Badge, Icon } from "../../ui.tsx";
import "./projects.css";

export const PROJECT = "projects_project";
export const TASK = "projects_task";
export const MILESTONE = "projects_milestone";

const OPEN_SHOWN = 8;
const shortDay = (day: unknown) =>
  typeof day === "string" && day
    ? fmt.dateOf(new Date(`${day.slice(0, 10)}T12:00:00Z`), {
        day: "numeric",
        month: "short",
        timeZone: "UTC",
      })
    : "";

/** The action that moves a task in `from` to done, if this person may run one. */
export function doneActionOf(task: ModelMeta, from: string): Command | undefined {
  return task.actions.find((a) => a.field === "state" && a.from === from && a.to === "done");
}

type TaskCounts = { all: number; done: number };

/** How many tasks of the project are not cancelled, and how many of them are done. The server
 *  counts them all, however many there are; asked again after every write. */
function useTaskCounts(project: string, enabled: boolean): TaskCounts | null {
  const d = useData();
  const [counts, setCounts] = useState<TaskCounts | null>(null);
  useEffect(() => {
    if (!enabled) return;
    let live = true;
    void aggregate(d.token, TASK, {
      filter: [{ field: "project_id", op: "eq", value: project }],
      group_by: [{ field: "state" }],
    }).then((r) => {
      if (!live) return;
      if ("error" in r) return setCounts(null);
      const of = (s: string) => r.groups.find((g) => g.key.state === s)?.count ?? 0;
      setCounts({ all: r.total - of("cancelled"), done: of("done") });
    });
    return () => {
      live = false;
    };
  }, [d.token, d.mutations, project, enabled]);
  return counts;
}

/** The records of `model` that belong to the project, asked again after every write. */
function useOfProject(
  model: string,
  project: string,
  enabled: boolean,
  { open = false, limit = 500 } = {},
) {
  const d = useData();
  const [rows, setRows] = useState<Row[] | null>(null);
  useEffect(() => {
    if (!enabled) return;
    let live = true;
    void search(d.token, model, {
      filter: [
        { field: "project_id", op: "eq", value: project },
        ...(open
          ? (["done", "cancelled"] as const).map((v) => ({
              field: "state",
              op: "ne" as const,
              value: v,
            }))
          : []),
      ],
      order: [{ field: "due_on", dir: "asc" }],
      limit,
    }).then((r) => {
      if (live) setRows("error" in r ? [] : r.rows);
    });
    return () => {
      live = false;
    };
  }, [d.token, d.mutations, model, project, enabled, open, limit]);
  return rows;
}

const ENTRY = "timesheets_entry";

/**
 * The minutes logged on the project's tasks (the server takes at most 1000 of them in one filter);
 * null while they load, or when there are more tasks than that, so no part is shown as the whole.
 */
function useSpent(project: string, enabled: boolean): number | null {
  const d = useData();
  const [spent, setSpent] = useState<number | null>(null);
  useEffect(() => {
    if (!enabled) return;
    let live = true;
    void (async () => {
      const tasks = await search(d.token, TASK, {
        filter: [{ field: "project_id", op: "eq", value: project }],
        limit: 1000,
      });
      if ("error" in tasks || tasks.total > tasks.rows.length) return live && setSpent(null);
      if (!tasks.rows.length) return live && setSpent(0);
      const sum = await aggregate(d.token, ENTRY, {
        filter: [{ field: "task_id", op: "in", value: tasks.rows.map((t) => t.id) }],
        measures: [{ op: "sum", field: "minutes" }],
      });
      if (live) setSpent("error" in sum ? null : (sum.groups[0]?.measures["sum:minutes"] ?? 0));
    })();
    return () => {
      live = false;
    };
  }, [d.token, d.mutations, project, enabled]);
  return spent;
}

export function ProjectPanel({ row, busy }: RecordExtProps) {
  const d = useData();
  const task = d.models.get(TASK)?.model;
  const milestone = d.models.get(MILESTONE)?.model;
  const counts = useTaskCounts(row.id, !!task);
  const tasks = useOfProject(TASK, row.id, !!task, { open: true, limit: OPEN_SHOWN });
  const entry = d.models.get(ENTRY)?.model;
  const spent = useSpent(row.id, !!task && !!entry);
  const milestones = useOfProject(MILESTONE, row.id, !!milestone);
  const [title, setTitle] = useState("");
  // Nothing the person is using is disabled while a command runs: a disabled box loses the focus.
  const ticking = useRef(new Set<string>());
  const adding = useRef<Promise<void>>(Promise.resolve());
  const addBox = useRef<HTMLInputElement>(null);
  const panel = useRef<HTMLElement>(null);
  // The box of a ticked task goes with its row: where the focus goes then.
  const [ticked, setTicked] = useState<{ gone: string; next?: string } | null>(null);
  useEffect(() => {
    if (!ticked || tasks?.some((x) => x.id === ticked.gone)) return;
    setTicked(null);
    if (document.activeElement && document.activeElement !== document.body) return;
    const box = ticked.next
      ? panel.current?.querySelector<HTMLElement>(`[data-task="${ticked.next}"]`)
      : null;
    (box ?? addBox.current)?.focus();
  }, [tasks, ticked]);
  const today = todayIn(getTime().zone);

  const all = counts?.all ?? 0;
  const done = counts?.done ?? 0;
  const openCount = all - done;
  const open = tasks ?? [];
  // The server's formula (done over not cancelled, rounded half up), counted anew after a write,
  // so a tick moves it at once; the stored value until the counts have loaded.
  const progress = counts ? (all ? Math.round((done * 100) / all) : 0) : Number(row.progress ?? 0);
  const estimate = Number(row.estimate_minutes ?? 0);
  const deadline = typeof row.deadline === "string" ? row.deadline : "";
  const late = !!deadline && deadline < today && row.state !== "done";
  const stateOf = (m: ModelMeta | undefined): FieldMeta | undefined =>
    m?.fields.find((f) => f.name === "state");
  const st = encodeState({ facets: [{ op: "is", f: "project_id", v: [row.id] }], group: [] });
  const allTasks = d.linkTo(TASK, { st });

  const tick = async (r: Row, box: HTMLElement) => {
    const a = task && doneActionOf(task, String(r.state ?? ""));
    if (!a || ticking.current.has(r.id)) return;
    ticking.current.add(r.id);
    if (document.activeElement === box)
      setTicked({ gone: r.id, next: open[open.findIndex((x) => x.id === r.id) + 1]?.id });
    const out = await d.run(a.id, { id: r.id });
    ticking.current.delete(r.id);
    if (out.kind === "error") d.notify(serverMessage(out.message), "error");
    else if (out.kind === "approval") notifySent(d.notify, out.planId);
    if (out.kind !== "ok") setTicked(null);
  };

  // The box is emptied at once and takes the next title; the titles are sent in the order typed.
  const add = (e: FormEvent) => {
    e.preventDefault();
    const text = title.trim();
    if (!text) return;
    setTitle("");
    // The Add button goes with the text: whoever pressed it types the next title in the box.
    addBox.current?.focus();
    adding.current = adding.current.then(async () => {
      const out = await d.run(`${TASK}.create`, { title: text, project_id: row.id });
      if (out.kind === "error") {
        d.notify(serverMessage(out.message), "error");
        setTitle((typed) => typed || text);
      }
    });
  };

  const shownMilestones = milestones ?? [];
  return (
    <section ref={panel} className="prj-panel" aria-label={t("Project progress")}>
      <div className="prj-progress">
        <div className="prj-progress-head">
          <span className="prj-pct num">{fmt.percent(progress / 100, 0)}</span>
          <span className="prj-progress-text">
            {!counts
              ? ""
              : all
                ? t("{done} of {count, plural, one {# task} other {# tasks}} done", {
                    done: String(done),
                    count: all,
                  })
                : t("No tasks yet")}
          </span>
        </div>
        <PercentBar share={Math.max(0, Math.min(1, progress / 100))} />
        <dl className="prj-facts">
          {estimate > 0 && (
            <div>
              <dt>{t("Estimated")}</dt>
              <dd className="num">{durationText(estimate)}</dd>
            </div>
          )}
          {entry && !!spent && (
            <div className={estimate > 0 && spent > estimate ? "over" : undefined}>
              {/* A person who sees only their own entries reads their own time, not the project's. */}
              <dt>{seesOthers(entry) ? t("Spent") : t("Your time")}</dt>
              <dd className="num">{durationText(spent)}</dd>
            </div>
          )}
          {deadline && (
            <div className={late ? "late" : undefined}>
              <dt>{t("Deadline")}</dt>
              <dd>
                {late && <Icon name="warning" size={14} />}
                {shortDay(deadline)}
              </dd>
            </div>
          )}
          {openCount > 0 && (
            <div>
              <dt>{t("Open tasks")}</dt>
              <dd className="num">{fmt.integer(openCount)}</dd>
            </div>
          )}
        </dl>
      </div>

      {milestone && shownMilestones.length > 0 && (
        <div className="prj-block">
          <h3 className="prj-h">{t("Milestones")}</h3>
          <ol className="prj-strip">
            {shownMilestones.map((m) => {
              const href = d.linkTo(MILESTONE, { id: m.id });
              const overdue =
                m.state === "pending" && typeof m.due_on === "string" && m.due_on < today;
              return (
                <li key={m.id} className={`prj-stone s-${String(m.state ?? "")}`}>
                  <span className="prj-dot" aria-hidden="true" />
                  <a className="prj-stone-name" href={href ?? undefined}>
                    {String(m.name ?? "")}
                  </a>
                  <span className={`prj-stone-date${overdue ? " late" : ""}`}>
                    {shortDay(m.due_on)}
                  </span>
                  <Badge field={stateOf(milestone)} value={String(m.state ?? "")} />
                </li>
              );
            })}
          </ol>
        </div>
      )}

      {task && (
        <div className="prj-block">
          <div className="prj-block-head">
            <h3 className="prj-h">{t("Open tasks")}</h3>
            {allTasks && (
              <a href={allTasks} className="prj-all">
                {t("All tasks")}
                <Icon name="chevron-right" size={14} />
              </a>
            )}
          </div>
          {counts && openCount === 0 && (
            <p className="hint prj-none">
              {all ? t("Every task is done.") : t("Add the first task below.")}
            </p>
          )}
          {open.length > 0 && (
            <ul className="prj-tasks">
              {open.map((r) => {
                const a = doneActionOf(task, String(r.state ?? ""));
                const name = String(r.title ?? "");
                const due = typeof r.due_on === "string" ? r.due_on : "";
                return (
                  <li key={r.id} className="prj-task">
                    {/* The label is the tap target (44 px on touch), not the small box alone. */}
                    <label className="prj-tick">
                      <input
                        type="checkbox"
                        className="prj-check"
                        aria-label={t("Mark {task} as done", { task: name })}
                        data-task={r.id}
                        checked={false}
                        disabled={!a || busy}
                        onChange={(e) => void tick(r, e.currentTarget)}
                      />
                    </label>
                    <a className="prj-task-name" href={d.linkTo(TASK, { id: r.id }) ?? undefined}>
                      {name}
                    </a>
                    <span className="prj-task-meta">
                      {typeof r.assignee === "string" && r.assignee && (
                        <span className="prj-who">{r.assignee}</span>
                      )}
                      {due && (
                        <span className={`prj-due${due < today ? " late" : ""}`}>
                          {shortDay(due)}
                        </span>
                      )}
                      <Badge field={stateOf(task)} value={String(r.state ?? "")} />
                    </span>
                  </li>
                );
              })}
              {openCount > open.length && (
                <li className="hint prj-more">
                  {t("and {count} more", { count: String(openCount - open.length) })}
                </li>
              )}
            </ul>
          )}
          {/* A done project takes no new task; the server refuses one too (ref_filter). */}
          {task.can_create && row.state !== "done" && (
            <form className="prj-add" onSubmit={add}>
              <Icon name="plus" size={16} />
              <input
                ref={addBox}
                type="text"
                value={title}
                aria-label={t("New task title")}
                placeholder={t("Add a task…")}
                onChange={(e) => setTitle(e.target.value)}
              />
              {title.trim() && (
                <button type="submit" className="btn small primary">
                  {t("Add")}
                </button>
              )}
            </form>
          )}
        </div>
      )}
    </section>
  );
}
