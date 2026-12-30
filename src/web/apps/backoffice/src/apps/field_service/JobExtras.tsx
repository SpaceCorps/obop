// Field Service on a job: the customer's sign-off and the printed job report.
// - "Customer signs" (a job in progress that needs a sign-off and has none): the customer sees the
//   report, the parts and their total, types their name and taps Sign, which runs
//   `field_service_job.sign` with `signed_by`. Sign waits until the parts are there: parts that are
//   loading or could not be loaded are not "no parts", here and on the printed report. The server
//   stamps the day and fixes the job, its parts and its report; "Complete job" then runs
//   `field_service_job.close`, and "Change after signing" (`take_back`) removes the signature.
//   `complete` is refused while a required sign-off is missing (its `signed` assertion). "Change
//   after signing" is the record panel's own button: /api/meta lists an action only to who may run
//   it, so only a field service manager sees it.
// - "Print report": the job, the site, the parts used, the work report and the sign-off on paper
//   (a PrintSheet, shown on paper only). It reads `field_service_part.search`.
import { useEffect, useRef, useState } from "react";
import { Button, Dialog, Input, Notice, t } from "@obop/ui";
import { call, type Row } from "../../api.ts";
import { notifySent } from "../../approvals/sent.ts";
import { useData } from "../../data.tsx";
import type { RecordExtProps } from "../../extensions.ts";
import { companyDay, formatDate, money, optionLabel } from "../../format.ts";
import { clockText, shownNumber } from "../../inputs/display.ts";
import { actionConfirm, actionDone, actionTitle, modelPlural } from "../../labels.ts";
import { serverMessage } from "../../serverMessage.ts";
import { PrintSheet } from "../sales/PrintSheet.tsx";
import { JOB, PART, needsSignature, siteText } from "./job.ts";
import "../sales/sales.css";
import "./field_service.css";

const str = (v: unknown) => (typeof v === "string" ? v : "");
const num = (v: unknown) => (typeof v === "number" && Number.isFinite(v) ? v : 0);

/** The customer signs the job off: what they sign for, their name and today's date. */
export function SignOff({ row, busy }: RecordExtProps) {
  const d = useData();
  const [open, setOpen] = useState(false);
  const [name, setName] = useState("");
  const [working, setWorking] = useState(false);
  // The Enter key is not locked by the button's `working`, and a second press can come before a draw.
  const signing = useRef(false);
  const nameBox = useRef<HTMLInputElement>(null);
  const parts = useParts(open ? row.id : null);
  const cmd = d.models.get(JOB)?.model.actions.find((c) => c.id === `${JOB}.sign`);
  if (!needsSignature(row) || !cmd) return null;

  const sign = async () => {
    const who = name.trim();
    if (!who || !parts.rows || signing.current) return;
    signing.current = true;
    setWorking(true);
    try {
      const r = await d.run(cmd.id, { id: row.id, signed_by: who });
      if (r.kind === "ok") {
        setOpen(false);
        d.notify(t("Signed by {name}", { name: who }), "ok");
      } else if (r.kind === "approval") {
        setOpen(false);
        notifySent(d.notify, r.planId);
      } else d.notify(serverMessage(r.message), "error");
    } finally {
      signing.current = false;
      setWorking(false);
    }
  };

  return (
    <>
      <Button
        icon="edit"
        variant="primary"
        disabled={busy}
        onClick={() => {
          setName(str(row.site_contact_name));
          setOpen(true);
        }}
      >
        {t("Customer signs")}
      </Button>
      {open && (
        <Dialog
          open
          size="sm"
          onClose={() => !working && setOpen(false)}
          title={t("Sign off the work")}
          footer={
            <>
              <Button onClick={() => setOpen(false)} disabled={working}>
                {t("Cancel")}
              </Button>
              <Button
                variant="primary"
                loading={working}
                disabled={!name.trim() || !parts.rows}
                onClick={() => void sign()}
              >
                {t("Sign")}
              </Button>
            </>
          }
        >
          <form
            className="fs-sign"
            noValidate
            onSubmit={(e) => {
              e.preventDefault();
              void sign();
            }}
          >
            <p className="fs-sign-job">{str(row.name)}</p>
            {str(row.work_report) && <p className="fs-sign-report">{str(row.work_report)}</p>}
            <SignedParts
              parts={parts}
              onRetry={() => {
                parts.retry();
                // The button that was pressed goes away.
                nameBox.current?.focus();
              }}
            />
            <Input
              ref={nameBox}
              label={t("Name of the person signing")}
              required
              value={name}
              autoFocus
              autoComplete="off"
              onChange={(e) => setName(e.target.value)}
            />
            <p className="hint">
              {t("By signing, the customer confirms that the work was done on {date}.", {
                date: formatDate(companyDay()),
              })}{" "}
              {t("After signing, the job, its parts and its report stay as they are.")}
            </p>
          </form>
        </Dialog>
      )}
    </>
  );
}

/**
 * Complete, drawn here instead of the generic button (`overrides` in the registration): while the
 * customer still has to sign, "Customer signs" is the one primary action and Complete is not
 * offered; once signed (or when no sign-off is needed) it runs `field_service_job.complete` with
 * the action's own name and question. The server keeps the rule (the `signed` assertion).
 */
export function CompleteJob({ model, row, busy }: RecordExtProps) {
  const d = useData();
  const [working, setWorking] = useState(false);
  const cmd = model.actions.find((c) => c.id === `${JOB}.complete`);
  if (!cmd || row.state !== "in_progress" || needsSignature(row)) return null;
  const label = actionTitle(cmd);
  const complete = async () => {
    const question = actionConfirm(cmd);
    if (question && !(await d.confirm(question, label, t("Cancel")))) return;
    setWorking(true);
    try {
      const r = await d.run(cmd.id, { id: row.id });
      if (r.kind === "ok") d.notify(actionDone(cmd) || t("Job done"), "ok");
      else if (r.kind === "approval") notifySent(d.notify, r.planId);
      else d.notify(serverMessage(r.message), "error");
    } finally {
      setWorking(false);
    }
  };
  return (
    <Button
      icon="check"
      variant="primary"
      loading={working}
      disabled={busy || working}
      onClick={() => void complete()}
    >
      {label}
    </Button>
  );
}

export function PrintJob({ busy }: RecordExtProps) {
  return (
    <Button icon="printer" disabled={busy} onClick={() => window.print()}>
      {t("Print report")}
    </Button>
  );
}

/** What is known of a job's parts: `rows` is null until they are loaded, or when that failed. */
type PartsRead = { rows: Row[] | null; failed: boolean; message: string };
const LOADING: PartsRead = { rows: null, failed: false, message: "" };
/** Without the parts model, or access to it, there is nothing to wait for. */
const NO_PARTS: PartsRead = { rows: [], failed: false, message: "" };

/**
 * The parts of a job, reloaded after every write; null is no job, which forgets what was read. The
 * last answer stays while they are read again, and goes when that fails: it may be out of date.
 */
function useParts(job: string | null): PartsRead & { retry: () => void } {
  const d = useData();
  const [read, setRead] = useState(LOADING);
  const [tries, setTries] = useState(0);
  const can = d.models.has(PART);
  useEffect(() => {
    if (!can || !job) {
      setRead(LOADING);
      return;
    }
    let live = true;
    void call(d.token, `${PART}.search`, {
      filter: [{ field: "job_id", op: "eq", value: job }],
      limit: 500,
    }).then((r) => {
      if (!live) return;
      if (r.kind === "ok") setRead({ ...LOADING, rows: (r.value as { rows: Row[] }).rows });
      else setRead({ rows: null, failed: true, message: r.kind === "error" ? r.message : "" });
    });
    return () => {
      live = false;
    };
  }, [d.token, job, can, d.mutations, tries]);
  const retry = () => {
    setRead(LOADING);
    setTries((n) => n + 1);
  };
  return { ...(can ? read : NO_PARTS), retry };
}

/** The parts of the job and their total, as the customer signs for them. */
function PartsTable({ parts }: { parts: Row[] }) {
  const d = useData();
  const total = parts.reduce((s, p) => s + num(p.quantity) * num(p.unit_price), 0);
  return (
    <table>
      <thead>
        <tr>
          <th>{t("Part")}</th>
          <th className="num">{t("Quantity")}</th>
          <th className="num">{t("Unit price")}</th>
          <th className="num">{t("Amount")}</th>
        </tr>
      </thead>
      <tbody>
        {parts.map((p) => (
          <tr key={p.id}>
            <td>
              {d.refText("product", str(p.product_id))}
              {str(p.note) && ` (${str(p.note)})`}
            </td>
            <td className="num">{num(p.quantity)}</td>
            <td className="num">{money(num(p.unit_price))}</td>
            <td className="num">{money(num(p.quantity) * num(p.unit_price))}</td>
          </tr>
        ))}
      </tbody>
      <tfoot>
        <tr>
          <th colSpan={3}>{t("Total")}</th>
          <td className="num">{money(total)}</td>
        </tr>
      </tfoot>
    </table>
  );
}

/** The parts in the sign dialog, or why they are not there; nothing when the job has none. */
function SignedParts({ parts, onRetry }: { parts: PartsRead; onRetry: () => void }) {
  if (parts.failed)
    return (
      <Notice
        tone="danger"
        title={t("Could not load records")}
        action={<Button onClick={onRetry}>{t("Try again")}</Button>}
      >
        {serverMessage(parts.message)}
      </Notice>
    );
  if (!parts.rows)
    return (
      <p className="hint" role="status">
        {t("Loading…")}
      </p>
    );
  return parts.rows.length ? (
    <div className="fs-sign-parts">
      <PartsTable parts={parts.rows} />
    </div>
  ) : null;
}

/** The parts on paper. Paper cannot try again, so it says when they are missing from it. */
function PrintedParts({ parts }: { parts: PartsRead }) {
  const info = useData().models.get(PART);
  if (parts.rows) return parts.rows.length ? <PartsTable parts={parts.rows} /> : null;
  return (
    <section>
      <h2>{info && modelPlural(info.model, info.module.id)}</h2>
      <p className="fs-print-text">{parts.failed ? t("Could not load records") : t("Loading…")}</p>
    </section>
  );
}

/** The job report as it prints: hidden on screen, the only thing on paper. */
export function JobReport({ row }: RecordExtProps) {
  const d = useData();
  const parts = useParts(row.id);
  const model = d.models.get(JOB)?.model;
  const stateField = model?.fields.find((f) => f.name === "state");
  const customer = str(row.customer_id) ? d.refText("party", str(row.customer_id)) : "";
  const tech = str(row.technician_id) ? d.refText("hr_employee", str(row.technician_id)) : "";
  const start = clockText(row.scheduled_start_minute);
  const length = shownNumber("duration_minutes", row.planned_minutes);
  return (
    <PrintSheet>
      <article className="so-print fs-print">
        <header>
          <h1>{t("Job report")}</h1>
          <p className="so-print-no">{str(row.name)}</p>
        </header>
        <dl className="so-print-meta">
          {customer && (
            <div>
              <dt>{t("Customer")}</dt>
              <dd>{customer}</dd>
            </div>
          )}
          {siteText(row) && (
            <div>
              <dt>{t("Site")}</dt>
              <dd>{[str(row.site_name), siteText(row)].filter(Boolean).join(", ")}</dd>
            </div>
          )}
          <div>
            <dt>{t("Date")}</dt>
            <dd>
              {formatDate(str(row.scheduled_on))}
              {start && ` ${start}`}
              {length && ` (${length})`}
            </dd>
          </div>
          {tech && (
            <div>
              <dt>{t("Technician")}</dt>
              <dd>{tech}</dd>
            </div>
          )}
          <div>
            <dt>{t("Status")}</dt>
            <dd>{optionLabel(str(row.state), stateField)}</dd>
          </div>
        </dl>
        {str(row.description) && (
          <section>
            <h2>{t("Task")}</h2>
            <p className="fs-print-text">{str(row.description)}</p>
          </section>
        )}
        <section>
          <h2>{t("Work done")}</h2>
          <p className="fs-print-text">{str(row.work_report) || "—"}</p>
        </section>
        <PrintedParts parts={parts} />
        <section className="fs-print-sign">
          <h2>{t("Customer sign-off")}</h2>
          {str(row.signed_by) ? (
            <p>
              {t("Signed by {name} on {date}", {
                name: str(row.signed_by),
                date: formatDate(str(row.signed_on)),
              })}
            </p>
          ) : (
            <p className="fs-print-line">{t("Name and signature")}</p>
          )}
        </section>
      </article>
    </PrintSheet>
  );
}
