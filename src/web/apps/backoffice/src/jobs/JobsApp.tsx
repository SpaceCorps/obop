import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Badge, Table, t, useWorded } from "@obop/ui";
import { call, type Row } from "../api.ts";
import type { App } from "../Chrome.tsx";
import { useData, useRows } from "../data.tsx";
import { serverMessage } from "../serverMessage.ts";
import { href } from "../route.ts";
import { Button, EmptyState, Notice, Skeleton, Stat } from "../ui.tsx";
import { momentText } from "../format.ts";

/** What `background_work.status` says about the server that answers. */
export type Running = {
  attached: boolean;
  scheduler: boolean;
  workers: boolean;
  /** The build has a job handler: without one, no queue's job runs anywhere it does. */
  handlers: boolean;
};

/** The one line that says whether background work runs (U041). */
export function runningText(r: Running): string {
  if (!r.attached)
    return t(
      "Background work is not set up here. Run {migrate} once, then start the server with {roles}.",
      { migrate: "obop migrate jobs", roles: "--roles http,jobs" },
    );
  if (!r.handlers)
    return t(
      "Background work is set up, but no app on this server has jobs to run, so a job put in a queue waits.",
    );
  if (r.scheduler && r.workers) return t("Background work runs on this server.");
  return t(
    "Background work is set up, but this server does not run all of it. Start it with {roles}, or run another process with {jobs}.",
    { roles: "--roles http,jobs", jobs: "--roles jobs" },
  );
}

/** How often the page asks again. */
const REFRESH_MS = 5_000;

const when = (iso: unknown) => {
  const ms = typeof iso === "string" ? Date.parse(iso) : NaN;
  return Number.isNaN(ms) ? "—" : momentText(ms);
};

const num = (v: unknown) => (typeof v === "number" ? v : Number(v) || 0);
const text = (v: unknown) => (typeof v === "string" ? v : v == null ? "" : String(v));

/**
 * The Jobs page (D100, J3): whether background work runs, the queues with their counts and a pause
 * or resume for each, the jobs that run now, and those that failed for good with a Run again button. Everything is read and changed through
 * the commands of the models `queue` and `job`, so what a button does is what `obop call queue
 * pause` does, with the same permission, approval rule and security log.
 */
export function JobsApp({ app }: { app: App }) {
  const d = useData();
  const queues = useRows("queue");
  const jobs = useRows("job");
  const [error, setError] = useWorded();
  const [busy, setBusy] = useState("");
  const [running, setRunning] = useState<Running | null>(null);
  useEffect(() => {
    let live = true;
    void call(d.token, "background_work.status").then((r) => {
      if (live && r.kind === "ok") setRunning(r.value as Running);
    });
    return () => {
      live = false;
    };
  }, [d.token]);
  // The loaders are new functions on every render; the timer reads the latest through a ref.
  const loaders = useRef({ queues: queues.reload, jobs: jobs.reload });
  loaders.current = { queues: queues.reload, jobs: jobs.reload };
  const reloadAll = useCallback(
    () => Promise.all([loaders.current.queues(), loaders.current.jobs()]),
    [],
  );

  // The page keeps itself current: a worker finishes a job and the count moves.
  useEffect(() => {
    const id = window.setInterval(() => void reloadAll(), REFRESH_MS);
    return () => window.clearInterval(id);
  }, [reloadAll]);

  const act = useCallback(
    async (key: string, command: string, body: object, done: string) => {
      setBusy(key);
      setError(null);
      const r = await d.run(command, body);
      setBusy("");
      if (r.kind === "ok") {
        d.notify(done);
      } else if (r.kind === "approval") {
        d.notify(t("Sent for approval: a person must approve it before it happens."), "info");
      } else {
        const message = r.message;
        setError(() => serverMessage(message));
      }
      await reloadAll();
    },
    [d, reloadAll, setError],
  );

  const q = queues.rows as Row[];
  const j = jobs.rows as Row[];
  const runningJobs = useMemo(
    () =>
      j
        .filter((x) => x.state === "running")
        .sort((a, b) => text(a.lease_until).localeCompare(text(b.lease_until))),
    [j],
  );
  const dead = useMemo(
    () =>
      j
        .filter((x) => x.state === "dead")
        .sort((a, b) => text(b.finished_at).localeCompare(text(a.finished_at))),
    [j],
  );
  const sum = (f: string) => q.reduce((n, x) => n + num(x[f]), 0);
  const loaded = queues.loaded && jobs.loaded;
  const failed = queues.error || jobs.error;

  const scheduleLink = href({ app: app.id, model: "schedule" });
  const jobsLink = href({ app: app.id, model: "job" });
  const queueLink = href({ app: app.id, model: "queue" });

  return (
    <section className="main panel jb" aria-label={app.name}>
      <h1 className="sr-only">{t("Jobs")}</h1>
      <div className="controlpanel">
        <div className="cp-top">
          <div className="crumbs">
            <strong>{app.name}</strong>
          </div>
        </div>
      </div>
      <div className="content pad">
        <div className="jb-page">
          {failed && !loaded ? (
            <EmptyState title={t("Could not load the jobs")} hint={serverMessage(String(failed))} />
          ) : !loaded ? (
            <Skeleton rows={5} cols={4} />
          ) : (
            <>
              {running &&
                (running.attached && running.scheduler && running.workers ? (
                  <p className="hint" role="status">
                    {runningText(running)}
                  </p>
                ) : (
                  <Notice tone="warning">{runningText(running)}</Notice>
                ))}

              <div className="jb-stats" role="group" aria-label={t("Totals")}>
                <Stat label={t("Waiting")} value={sum("queued")} />
                <Stat
                  label={t("Running")}
                  value={sum("running")}
                  tone={sum("running") ? "accent" : undefined}
                />
                <Stat label={t("Done")} value={sum("done")} tone="success" />
                <Stat
                  label={t("Failed for good")}
                  value={sum("dead")}
                  tone={sum("dead") ? "danger" : undefined}
                />
              </div>

              {error && (
                <Notice tone="danger" title={t("That did not work")}>
                  {error}
                </Notice>
              )}

              <section aria-labelledby="jb-queues">
                <div className="jb-head">
                  <h2 id="jb-queues">{t("Queues")}</h2>
                  <a href={queueLink}>{t("Open as a list")}</a>
                </div>
                {q.length === 0 ? (
                  <EmptyState
                    title={t("No queues yet")}
                    hint={t("A queue appears here as soon as a job names it.")}
                  />
                ) : (
                  <Table caption={t("Queues")} stack>
                    <thead>
                      <tr>
                        <th scope="col">{t("Queue")}</th>
                        <th scope="col">{t("State")}</th>
                        <th scope="col" className="num">
                          {t("Waiting")}
                        </th>
                        <th scope="col" className="num">
                          {t("Running")}
                        </th>
                        <th scope="col" className="num">
                          {t("Done")}
                        </th>
                        <th scope="col" className="num">
                          {t("Failed")}
                        </th>
                        <th scope="col">{t("Oldest waiting")}</th>
                        <th scope="col">
                          <span className="sr-only">{t("Actions")}</span>
                        </th>
                      </tr>
                    </thead>
                    <tbody>
                      {q.map((x) => {
                        const name = text(x.name || x.id);
                        const paused = x.paused === true;
                        return (
                          <tr key={x.id} data-queue={name}>
                            <th scope="row" data-label={t("Queue")}>
                              {name}
                            </th>
                            <td data-label={t("State")}>
                              {paused ? (
                                <>
                                  <Badge tone="warning">{t("Paused")}</Badge>
                                  {text(x.paused_reason) && (
                                    <span className="hint block">{text(x.paused_reason)}</span>
                                  )}
                                </>
                              ) : (
                                <Badge tone="success">{t("Active")}</Badge>
                              )}
                            </td>
                            <td className="num" data-label={t("Waiting")}>
                              {num(x.queued)}
                            </td>
                            <td className="num" data-label={t("Running")}>
                              {num(x.running)}
                            </td>
                            <td className="num" data-label={t("Done")}>
                              {num(x.done)}
                            </td>
                            <td className="num" data-label={t("Failed")}>
                              {num(x.dead)}
                            </td>
                            <td data-label={t("Oldest waiting")}>{when(x.oldest_queued)}</td>
                            <td data-label={t("Actions")}>
                              {paused ? (
                                <Button
                                  size="sm"
                                  icon="replay"
                                  loading={busy === `q:${name}`}
                                  onClick={() =>
                                    void act(
                                      `q:${name}`,
                                      "queue.resume",
                                      { id: name },
                                      t("Queue {name} resumed", { name }),
                                    )
                                  }
                                >
                                  {t("Resume")}
                                </Button>
                              ) : (
                                <Button
                                  size="sm"
                                  variant="secondary"
                                  loading={busy === `q:${name}`}
                                  onClick={() =>
                                    void act(
                                      `q:${name}`,
                                      "queue.pause",
                                      { id: name, reason: t("Paused from the Jobs page") },
                                      t("Queue {name} paused", { name }),
                                    )
                                  }
                                >
                                  {t("Pause")}
                                </Button>
                              )}
                            </td>
                          </tr>
                        );
                      })}
                    </tbody>
                  </Table>
                )}
              </section>

              <section aria-labelledby="jb-running">
                <div className="jb-head">
                  <h2 id="jb-running">{t("Running now")}</h2>
                  <a href={jobsLink}>{t("Open all jobs")}</a>
                </div>
                {runningJobs.length === 0 ? (
                  <p className="hint">{t("No job is running.")}</p>
                ) : (
                  <Table caption={t("Running now")} stack>
                    <thead>
                      <tr>
                        <th scope="col">{t("Kind")}</th>
                        <th scope="col">{t("Queue")}</th>
                        <th scope="col">{t("Worker")}</th>
                        <th scope="col" className="num">
                          {t("Attempt")}
                        </th>
                        <th scope="col">{t("Held until")}</th>
                      </tr>
                    </thead>
                    <tbody>
                      {runningJobs.map((x) => (
                        <tr key={x.id} data-job={x.id}>
                          <th scope="row" data-label={t("Kind")}>
                            {text(x.kind)}
                          </th>
                          <td data-label={t("Queue")}>{text(x.queue)}</td>
                          <td data-label={t("Worker")}>{text(x.lease_owner)}</td>
                          <td className="num" data-label={t("Attempt")}>
                            {num(x.attempts)}
                          </td>
                          <td data-label={t("Held until")}>{when(x.lease_until)}</td>
                        </tr>
                      ))}
                    </tbody>
                  </Table>
                )}
              </section>

              <section aria-labelledby="jb-dead">
                <div className="jb-head">
                  <h2 id="jb-dead">{t("Failed for good")}</h2>
                </div>
                {dead.length === 0 ? (
                  <p className="hint">{t("No job has failed for good.")}</p>
                ) : (
                  <Table caption={t("Failed for good")} stack>
                    <thead>
                      <tr>
                        <th scope="col">{t("Kind")}</th>
                        <th scope="col">{t("Queue")}</th>
                        <th scope="col">{t("Why it failed")}</th>
                        <th scope="col" className="num">
                          {t("Attempts")}
                        </th>
                        <th scope="col">{t("Finished")}</th>
                        <th scope="col">
                          <span className="sr-only">{t("Actions")}</span>
                        </th>
                      </tr>
                    </thead>
                    <tbody>
                      {dead.map((x) => (
                        <tr key={x.id} data-job={x.id}>
                          <th scope="row" data-label={t("Kind")}>
                            {text(x.kind)}
                          </th>
                          <td data-label={t("Queue")}>{text(x.queue)}</td>
                          <td className="jb-reason" data-label={t("Why it failed")}>
                            {text(x.dead_reason) || text(x.last_error) || "—"}
                          </td>
                          <td className="num" data-label={t("Attempts")}>
                            {num(x.attempts)}
                          </td>
                          <td data-label={t("Finished")}>{when(x.finished_at)}</td>
                          <td data-label={t("Actions")}>
                            <Button
                              size="sm"
                              icon="replay"
                              loading={busy === `j:${x.id}`}
                              onClick={() =>
                                void act(
                                  `j:${x.id}`,
                                  "job.revive",
                                  { id: x.id },
                                  t("The job runs again as soon as a worker is free"),
                                )
                              }
                            >
                              {t("Run again")}
                            </Button>
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </Table>
                )}
              </section>

              <p className="hint">
                {t(
                  "Only jobs administrators see the input and the errors of a job: open the job to read them. Schedules are listed under",
                )}{" "}
                <a href={scheduleLink}>{t("Schedules")}</a>.
              </p>
            </>
          )}
        </div>
      </div>
    </section>
  );
}
