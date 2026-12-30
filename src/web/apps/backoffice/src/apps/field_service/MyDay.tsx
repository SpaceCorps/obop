// Field Service: "My day" (`#/field_service/my-day`), the technician's list for today on a phone or
// at a desk. The jobs of the employee linked to the signed-in user (`hr_employee.user`), scheduled
// today and not cancelled, in order of their start time; each card has the address with a map link,
// the contact's phone and the one next step of the job (On my way, Start work, Complete). It only
// calls commands: `field_service_job.search` and the job's actions `depart`, `start` and
// `complete`, the calls an agent or the command line makes for the same thing (OR-4).
// A person who has no employee record, or may not see the employees, gets everybody's jobs. When
// that could not be found out, or the jobs could not be read, it says so and offers to try again.
import { useEffect, useRef, useState } from "react";
import { Badge, Button, EmptyState, Icon, Notice, Segmented, t } from "@obop/ui";
import { search, type Row } from "../../api.ts";
import type { App } from "../../Chrome.tsx";
import { useData } from "../../data.tsx";
import { companyDay, formatDate, optionLabel } from "../../format.ts";
import { notifySent } from "../../approvals/sent.ts";
import { actionConfirm, actionTitle } from "../../labels.ts";
import { clockText, linkOf, shownNumber } from "../../inputs/display.ts";
import { serverMessage } from "../../serverMessage.ts";
import { myEmployee, type MyEmployee } from "../hr/LeavePage.tsx";
import { JOB, nextStep, needsSignature, siteText } from "./job.ts";
import "./field_service.css";

type Who = "mine" | "all";

const str = (v: unknown) => (typeof v === "string" ? v : "");

/** The jobs that were read for one day and technician (`of`); `rows` is null until there are any. */
type JobsRead = { of: string; rows: Row[] | null; error: string };

/** The day of one session: nothing that was read for a person is shown to the next one. */
export function MyDay({ app }: { app: App }) {
  const { token } = useData();
  return <Day key={token} app={app} />;
}

function Day({ app }: { app: App }) {
  const d = useData();
  const model = d.models.get(JOB)?.model;
  const today = companyDay();
  const [me, setMe] = useState<MyEmployee | null>(null);
  const [who, setWho] = useState<Who>("mine");
  const [read, setRead] = useState<JobsRead>({ of: "", rows: null, error: "" });
  const [working, setWorking] = useState("");
  const heading = useRef<HTMLHeadingElement>(null);

  // Asked again with the jobs, such as when a lost connection is back: an employee that was found
  // is remembered. What is known stays when asking again fails.
  useEffect(() => {
    let live = true;
    void myEmployee(d.token).then(
      (r) => live && setMe((was) => (r.is === "failed" && was && was.is !== "failed" ? was : r)),
    );
    return () => {
      live = false;
    };
  }, [d.token, d.mutations]);

  const known = me !== null && me.is !== "failed";
  const mine = who === "mine" && me?.is === "one";
  const technician = mine ? me.id : "";
  // A list that was read for another day or technician is not the one asked for.
  const of = `${today} ${technician}`;
  const jobs = known && read.of === of ? read.rows : null;
  const error = me?.is === "failed" ? me.error : read.of === of ? read.error : "";
  useEffect(() => {
    if (!known) return;
    let live = true;
    void search(d.token, JOB, {
      filter: [
        { field: "scheduled_on", op: "eq", value: today },
        { field: "state", op: "ne", value: "cancelled" },
        ...(technician ? [{ field: "technician_id", op: "eq" as const, value: technician }] : []),
      ],
      order: [{ field: "scheduled_start_minute", dir: "asc" }],
      limit: 200,
    }).then((r) => {
      if (!live) return;
      if ("error" in r)
        setRead((was) => ({ of, rows: was.of === of ? was.rows : null, error: r.error }));
      else setRead({ of, rows: r.rows, error: "" });
    });
    return () => {
      live = false;
    };
  }, [d.token, today, known, technician, of, d.mutations]);

  const tryAgain = () => {
    // The button that was pressed goes away.
    heading.current?.focus();
    setMe((was) => (was?.is === "failed" ? null : was));
    setRead((was) => ({ ...was, error: "" }));
    d.refreshAll();
  };

  const stateField = model?.fields.find((f) => f.name === "state");
  // The same name and the same question as the action has on the job and the board.
  const command = (action: string) => model?.actions.find((c) => c.id === `${JOB}.${action}`);
  const run = async (job: Row, action: string, done: string) => {
    const cmd = command(action);
    const question = cmd && actionConfirm(cmd);
    if (cmd && question && !(await d.confirm(question, actionTitle(cmd), t("Cancel")))) return;
    setWorking(job.id);
    try {
      const r = await d.run(`${JOB}.${action}`, { id: job.id });
      if (r.kind === "ok") {
        d.notify(done, "ok");
        // The job as the action left it, so that its next step is right if the list cannot be read.
        const now = r.value as Partial<Row> | null;
        setRead((was) => ({
          ...was,
          rows: was.rows && was.rows.map((j) => (j.id === job.id ? { ...j, ...now } : j)),
        }));
      } else if (r.kind === "approval") notifySent(d.notify, r.planId);
      else d.notify(serverMessage(r.message), "error");
    } finally {
      setWorking("");
    }
  };

  const open = (job: Row) => {
    const to = d.linkTo(JOB, { id: job.id });
    if (to) location.hash = to;
  };

  const doneCount = (jobs ?? []).filter((j) => j.state === "done").length;
  // The one primary button of the screen: the next step of the first job that is not done.
  const nextId = (jobs ?? []).find((j) => j.state !== "done")?.id;
  const allJobs = d.linkTo(JOB);

  return (
    <section className="main panel overview fs-day" aria-labelledby="fs-day-title">
      <div className="content">
        <header className="fs-day-head">
          <div>
            <h1 id="fs-day-title" ref={heading} tabIndex={-1}>
              {t("My day")}
            </h1>
            <p className="hint">
              {formatDate(today)}
              {me?.is === "hidden" && ` · ${t("Everyone")}`}
              {jobs && jobs.length > 0 && (
                <>
                  {" · "}
                  {t("{done} of {count, plural, one {# job} other {# jobs}} done", {
                    done: doneCount,
                    count: jobs.length,
                  })}
                </>
              )}
            </p>
          </div>
          {me?.is === "one" && (
            <Segmented<Who>
              label={t("Whose jobs")}
              value={who}
              onChange={setWho}
              options={[
                { value: "mine", label: t("Mine") },
                { value: "all", label: t("Everyone") },
              ]}
            />
          )}
        </header>
        {me?.is === "none" && (jobs?.length || !error) && (
          <p className="hint fs-day-note">
            <Icon name="info" size={14} />
            {t(
              "Your user is not linked to an employee, so this shows every job of today. An HR manager links it on the employee record.",
            )}
          </p>
        )}
        {error && (
          <Notice
            tone="danger"
            title={t("Could not load records")}
            action={<Button onClick={tryAgain}>{t("Try again")}</Button>}
          >
            {serverMessage(error)}
          </Notice>
        )}
        {/* An empty list that could not be read again is not "no jobs" either. */}
        {!jobs?.length && error ? null : jobs === null ? (
          <div className="fs-day-list" aria-busy="true" aria-label={t("Loading")}>
            <div className="fs-job fs-wait" />
            <div className="fs-job fs-wait" />
          </div>
        ) : jobs.length === 0 ? (
          <EmptyState
            icon="calendar"
            title={mine ? t("No jobs for you today") : t("No jobs today")}
            hint={t("Jobs scheduled for today show up here in the order of their start.")}
            {...(allJobs
              ? { action: { label: t("See all jobs"), onClick: () => (location.hash = allJobs) } }
              : {})}
          />
        ) : (
          <ol className="fs-day-list">
            {jobs.map((job) => {
              const step = nextStep(job);
              const blocked = needsSignature(job);
              const address = siteText(job);
              const map = address ? linkOf("address", address) : null;
              const phone = str(job.site_contact_phone);
              const tel = phone ? linkOf("tel", phone) : null;
              const start = clockText(job.scheduled_start_minute);
              const length = shownNumber("duration_minutes", job.planned_minutes);
              const state = str(job.state);
              const primary = job.id === nextId;
              return (
                <li key={job.id} className={`fs-job${state === "done" ? " is-done" : ""}`}>
                  <div className="fs-job-time">
                    <strong>{start || "—"}</strong>
                    {length && <span className="hint">{length}</span>}
                  </div>
                  <div className="fs-job-body">
                    <div className="fs-job-top">
                      <button type="button" className="fs-job-title" onClick={() => open(job)}>
                        {str(job.name) || t("Job")}
                      </button>
                      <Badge tone={stateTone(state)}>{optionLabel(state, stateField)}</Badge>
                      {(job.priority === "high" || job.priority === "urgent") && (
                        <Badge tone={job.priority === "urgent" ? "danger" : "warning"}>
                          {optionLabel(
                            str(job.priority),
                            model?.fields.find((f) => f.name === "priority"),
                          )}
                        </Badge>
                      )}
                    </div>
                    {!!job.customer_id && (
                      <p className="fs-job-customer">{d.refText("party", str(job.customer_id))}</p>
                    )}
                    {address && (
                      <p className="fs-job-line">
                        <Icon name="home" size={15} />
                        <span className="fs-job-text">
                          {map ? (
                            <a href={map} target="_blank" rel="noreferrer noopener">
                              {address}
                            </a>
                          ) : (
                            address
                          )}
                        </span>
                      </p>
                    )}
                    {(phone || str(job.site_contact_name)) && (
                      <p className="fs-job-line">
                        <Icon name="user" size={15} />
                        <span className="fs-job-text">
                          {str(job.site_contact_name)}
                          {tel && (
                            <a href={tel} className="fs-job-tel">
                              {phone}
                            </a>
                          )}
                        </span>
                      </p>
                    )}
                    {!mine && !!job.technician_id && (
                      <p className="fs-job-line hint">
                        <Icon name="users" size={15} />
                        {d.refText("hr_employee", str(job.technician_id))}
                      </p>
                    )}
                    <div className="fs-job-actions">
                      {step && !blocked && (
                        <Button
                          variant={primary ? "primary" : "secondary"}
                          loading={working === job.id}
                          disabled={!!working}
                          onClick={() => void run(job, step.action, step.done)}
                        >
                          {command(step.action) ? actionTitle(command(step.action)!) : step.label}
                        </Button>
                      )}
                      {blocked && (
                        <Button
                          variant={primary ? "primary" : "secondary"}
                          icon="edit"
                          onClick={() => open(job)}
                        >
                          {t("Get signature")}
                        </Button>
                      )}
                      <Button variant="ghost" onClick={() => open(job)}>
                        {t("Open job")}
                      </Button>
                    </div>
                  </div>
                </li>
              );
            })}
          </ol>
        )}
        {app.id && allJobs && jobs !== null && jobs.length > 0 && (
          <p className="fs-day-foot">
            <a href={allJobs}>{t("All jobs")}</a>
          </p>
        )}
      </div>
    </section>
  );
}

function stateTone(state: string): "info" | "warning" | "success" | "neutral" {
  if (state === "done") return "success";
  if (state === "en_route" || state === "in_progress") return "warning";
  if (state === "scheduled") return "info";
  return "neutral";
}
