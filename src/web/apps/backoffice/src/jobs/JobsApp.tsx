import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Badge, Table, t, useWorded } from "@obop/ui";
import type { Row } from "../api.ts";
import type { App } from "../Chrome.tsx";
import { useData, useRows } from "../data.tsx";
import { serverMessage } from "../serverMessage.ts";
import { href } from "../route.ts";
import { Button, EmptyState, Notice, Skeleton, Stat } from "../ui.tsx";
import { momentText } from "../format.ts";

/** How often the page asks again. */
const REFRESH_MS = 5_000;

const when = (iso: unknown) => {
  const ms = typeof iso === "string" ? Date.parse(iso) : NaN;
  return Number.isNaN(ms) ? "—" : momentText(ms);
};

const num = (v: unknown) => (typeof v === "number" ? v : Number(v) || 0);
const text = (v: unknown) => (typeof v === "string" ? v : v == null ? "" : String(v));

/**
 * The Jobs page (D100, J3): the queues with their counts and a pause or resume for each, the jobs
 * that run now, and the dead letters with a Revive button. Everything is read and changed through
 * the commands of the models `queue` and `job`, so what a button does is what `obop call queue
 * pause` does, with the same permission, approval rule and security log.
 */
export function JobsApp({ app }: { app: App }) {
  const d = useData();
  const queues = useRows("queue");
  const jobs = useRows("job");
  const [error, setError] = useWorded();
  const [busy, setBusy] = useState("");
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
  const running = useMemo(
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
              <div className="jb-stats" role="group" aria-label={t("Totals")}>
                <Stat label={t("Waiting")} value={sum("queued")} />
                <Stat
                  label={t("Running")}
                  value={sum("running")}
                  tone={sum("running") ? "accent" : undefined}
                />
                <Stat label={t("Done")} value={sum("done")} tone="success" />
                <Stat
                  label={t("Dead letters")}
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
                    hint={t(
                      "A queue appears here as soon as a job names it. If the job store is not started on this instance (an administrator sets up the job schema once and starts the server with a jobs role), nothing is listed.",
                    )}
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
                          {t("Dead")}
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
                            <td className="num" data-label={t("Dead")}>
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
                {running.length === 0 ? (
                  <p className="hint">{t("No job is running.")}</p>
                ) : (
                  <Table caption={t("Running now")} stack>
                    <thead>
                      <tr>
                        <th scope="col">{t("Kind")}</th>
                        <th scope="col">{t("Queue")}</th>
                        <th scope="col">{t("Held by")}</th>
                        <th scope="col" className="num">
                          {t("Attempt")}
                        </th>
                        <th scope="col">{t("Lease ends")}</th>
                      </tr>
                    </thead>
                    <tbody>
                      {running.map((x) => (
                        <tr key={x.id} data-job={x.id}>
                          <th scope="row" data-label={t("Kind")}>
                            {text(x.kind)}
                          </th>
                          <td data-label={t("Queue")}>{text(x.queue)}</td>
                          <td data-label={t("Held by")}>{text(x.lease_owner)}</td>
                          <td className="num" data-label={t("Attempt")}>
                            {num(x.attempts)}
                          </td>
                          <td data-label={t("Lease ends")}>{when(x.lease_until)}</td>
                        </tr>
                      ))}
                    </tbody>
                  </Table>
                )}
              </section>

              <section aria-labelledby="jb-dead">
                <div className="jb-head">
                  <h2 id="jb-dead">{t("Dead letters")}</h2>
                </div>
                {dead.length === 0 ? (
                  <p className="hint">{t("No job is dead.")}</p>
                ) : (
                  <Table caption={t("Dead letters")} stack>
                    <thead>
                      <tr>
                        <th scope="col">{t("Kind")}</th>
                        <th scope="col">{t("Queue")}</th>
                        <th scope="col">{t("Why it is dead")}</th>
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
                          <td className="jb-reason" data-label={t("Why it is dead")}>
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
                                  t("Job revived: it runs again as soon as a worker is free"),
                                )
                              }
                            >
                              {t("Revive")}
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
                  "Payloads and errors are shown to jobs administrators only and are opened from a job. Schedules are listed under",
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
