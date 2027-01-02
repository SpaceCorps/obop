// "Bill time" on a project (K62): the approved, billable time of a period becomes a draft invoice
// for the project's customer at its hourly rate. The server does all of it in one typed command,
// `time_billing.create_invoice` (`obop call time_billing create_invoice project=WEB from=... to=...`
// on the command line, `POST /api/time_billing/create_invoice` over REST, the MCP tool
// `time_billing__create_invoice`): "Preview" is its dry run, "Create draft invoice" the real one,
// after a dry run that still says what the preview on the screen says.
// The customer and the rate are the project's unless changed here; the invoice stays a draft.
import { useEffect, useRef, useState } from "react";
import { fmt, getCurrency, t, useWorded } from "@obop/ui";
import { search, type FieldMeta, type ModelMeta, type Reply } from "../../api.ts";
import { companyDay, formatDate } from "../../format.ts";
import { useData } from "../../data.tsx";
import type { Edit } from "../../edit.ts";
import type { RecordExtProps } from "../../extensions.ts";
import { RefPicker } from "../../fields.tsx";
import { DateInput } from "../../inputs/DateInput.tsx";
import { encodeState } from "../../query.ts";
import { href, parse } from "../../route.ts";
import { openTime, serverMessage, unbilledPeriod } from "../../serverMessage.ts";
import { Button, Dialog, Input, Segmented } from "../../ui.tsx";
import "../supply.css";
import "./projects.css";

const INVOICE = "invoice";
const ENTRY = "timesheets_entry";
const TASK = "projects_task";
/** The period's days are typed as every date of the back office (DateInput reads no field key). */
const DAY = { name: "day", kind: "date", description: "" } as unknown as FieldMeta;

type Planned = {
  entries?: number;
  hours?: string;
  net?: number;
  invoice_id?: string;
  lines?: { description: string; amount: number }[];
  /** What the server says about the bill, such as what it leaves out. */
  notes?: string[];
};

type Period = { from: string; to: string };
/** A refusal, the period it was about and, when entries of it are to be approved, the tasks. */
type Refusal = Period & { raw: string; tasks: string[] };
/** What a message can ask the person to put right, or to look at again. */
type Asked = "customer" | "rate" | "period" | "preview";

/** How long a preview is on the screen before a press counts for it: longer than the two presses of a
 *  double click are apart. */
const SEEN_MS = 1000;
/** What a preview tells the person, to compare two of them. */
const told = ({ net, hours, entries, lines, notes }: Planned) =>
  JSON.stringify([net, hours, entries, lines, notes]);

/** The first and the last day of the month before `today` (YYYY-MM-DD). */
export function lastMonth(today: Date): { from: string; to: string } {
  const first = new Date(Date.UTC(today.getFullYear(), today.getMonth() - 1, 1));
  const last = new Date(Date.UTC(today.getFullYear(), today.getMonth(), 0));
  const day = (d: Date) => d.toISOString().slice(0, 10);
  return { from: day(first), to: day(last) };
}

/** What to type for a rate, with the decimal mark of the person's language ("95,00" in German). */
export function rateHint(currency: string): string {
  return t("Enter the hourly rate as an amount, such as {example}", {
    example: fmt.moneyInput(9500, currency),
  });
}

/**
 * Whether the person may bill time: the server needs invoicing.user and timesheets.manager. The
 * first shows as a create of invoices, the second as the approve action of a time entry, which
 * `/api/meta` lists only for a principal that may run it.
 */
export function mayBillTime(
  models: ReadonlyMap<string, { model: Pick<ModelMeta, "can_create" | "actions"> }>,
): boolean {
  const entry = models.get("timesheets_entry")?.model;
  return (
    !!models.get(INVOICE)?.model.can_create &&
    !!entry?.actions.some((a) => a.id === "timesheets_entry.approve")
  );
}

export function BillTimeAction({ row, fields, busy }: RecordExtProps) {
  const d = useData();
  const [open, setOpen] = useState(false);
  // Only where there is time to bill (Timesheets) and the person may bill it.
  if (!mayBillTime(d.models)) return null;
  return (
    <>
      <Button icon="invoicing" disabled={busy} onClick={() => setOpen(true)}>
        {t("Bill time")}
      </Button>
      {open && <BillDialog row={row} fields={fields} onClose={() => setOpen(false)} />}
    </>
  );
}

function BillDialog({
  row,
  fields,
  onClose,
}: {
  row: RecordExtProps["row"];
  fields: RecordExtProps["fields"];
  onClose: () => void;
}) {
  const d = useData();
  const cur = getCurrency();
  const customerField = fields.find((f) => f.name === "customer_id");
  const period = lastMonth(new Date(`${companyDay()}T12:00:00`));
  const [customer, setCustomer] = useState<Edit>(String(row.customer_id ?? ""));
  const rate0 = typeof row.hourly_rate === "number" ? fmt.moneyInput(row.hourly_rate, cur) : "";
  const [rate, setRate] = useState(rate0);
  const [from, setFrom] = useState(period.from);
  const [to, setTo] = useState(period.to);
  const [per, setPer] = useState<"entry" | "task">("task");
  const [plan, setPlan] = useState<Planned | null>(null);
  const [error, setError] = useWorded();
  const [refusal, setRefusal] = useState<Refusal | null>(null);
  const [working, setWorking] = useState(false);
  /** The preview that has been on the screen for `SEEN_MS`. */
  const [seen, setSeen] = useState<Planned | null>(null);
  const message = useRef<HTMLParagraphElement>(null);
  /** Counts the changes, to tell an answer about what was asked before one. */
  const changes = useRef(0);
  /** The field `error` is about; null when it is the server's. */
  const about = useRef<Asked | null>(null);
  const wrong = (field: Asked, say: () => string) => {
    about.current = field;
    setError(say);
  };

  useEffect(() => {
    if (!plan) return;
    // That it changed is said below it, often out of sight: the press would seem to do nothing.
    message.current?.scrollIntoView?.({ block: "nearest" });
    const timer = setTimeout(() => setSeen(plan), SEEN_MS);
    return () => clearTimeout(timer);
  }, [plan]);

  // The page can be left while the server works, also by signing out: then nobody else is told.
  const here = useRef(true);
  useEffect(() => {
    here.current = true;
    return () => {
      here.current = false;
    };
  }, []);
  const signedIn = () => here.current || sessionStorage.getItem("obop-token") === d.token;

  const minor = rate.trim() ? fmt.parseMoney(rate, cur)?.minor : undefined;
  const body = (dry: boolean, period: Period) => {
    const b: Record<string, unknown> = { project: row.id, ...period, per, dry_run: dry };
    if (customer) b.customer = String(customer);
    if (minor !== undefined) b.hourly_rate_minor = minor;
    return b;
  };
  // A day the server names is shown as the person's region writes it.
  const failure = (r: Reply) =>
    r.kind === "error"
      ? serverMessage(r.message).replace(/\d{4}-\d{2}-\d{2}/g, (day) => formatDate(day))
      : t("Sent for approval");

  /** The ids of the project's tasks, to filter its time by; none when there are more than the
   *  server takes in one filter. */
  async function projectTasks(): Promise<string[]> {
    const r = await search(d.token, TASK, {
      filter: [{ field: "project_id", op: "eq", value: row.id }],
      limit: 1000,
    });
    return "error" in r || r.total > r.rows.length ? [] : r.rows.map((x) => x.id);
  }

  /** The list of the project's billable entries of a period that are in `state`. */
  function entriesLink(at: Refusal, state: "draft" | "submitted"): string | null {
    const st = encodeState({
      facets: [
        { op: "is", f: "task_id", v: at.tasks },
        { op: "is", f: "state", v: [state] },
        { op: "bool", f: "billable", v: true },
        { op: "range", f: "worked_on", min: at.from, max: at.to },
      ],
      group: [],
    });
    const link = d.linkTo(ENTRY, { st });
    return link && href({ ...parse(link), view: "list" });
  }

  async function go(dry: boolean, period: Period = { from, to }) {
    setRefusal(null);
    about.current = null;
    // A project without a customer or a rate has them asked here; the server would answer with
    // its own field names (customer, hourly_rate_minor).
    if (!String(customer ?? "").trim()) {
      wrong("customer", () => t("Choose the customer to bill"));
      return;
    }
    if (!rate.trim() || minor === undefined) {
      wrong("rate", () => rateHint(cur));
      return;
    }
    const day = /^\d{4}-\d{2}-\d{2}$/;
    if (!day.test(period.from) || !day.test(period.to)) {
      wrong("period", () => t("Enter the first and the last day of the period as dates"));
      return;
    }
    if (period.from > period.to) {
      wrong("period", () => t("The first day of the period is after the last day."));
      return;
    }
    setWorking(true);
    setError("");
    const asked = changes.current;
    const send = (dry: boolean) => d.run("time_billing.create_invoice", body(dry, period));
    let r = await send(true);
    // The server works the invoice out anew, and others may have approved or billed time since the
    // preview: only what the person has seen is made.
    if (!dry && r.kind === "ok") {
      if (!signedIn()) return;
      const now = r.value as Planned;
      const edited = changes.current !== asked;
      if (edited || !plan || told(now) !== told(plan)) {
        const why = () =>
          edited
            ? t("You changed a field meanwhile, so no invoice was created.")
            : t("The preview has changed, so no invoice was created. Check it and try again.");
        setWorking(false);
        // Not in the dialog, where it would move the field that is being typed in.
        if (edited || !here.current) return d.notify(why(), "info");
        setPlan(now);
        return wrong("preview", why);
      }
      r = await send(false);
    }
    if (r.kind !== "ok") {
      const tasks = r.kind === "error" && openTime(r.message) ? await projectTasks() : [];
      setWorking(false);
      if (changes.current !== asked || !here.current) {
        // Not beside the new values; but whoever pressed Create hears that it failed.
        if (!dry && signedIn()) d.notify(failure(r), r.kind === "error" ? "error" : "info");
        return;
      }
      setPlan(null);
      setError(() => failure(r));
      if (r.kind === "error") setRefusal({ raw: r.message, ...period, tasks });
      return;
    }
    const p = r.value as Planned;
    if (dry) {
      setWorking(false);
      if (changes.current === asked) setPlan(p);
      return;
    }
    await d.changed(INVOICE);
    if (!signedIn()) return;
    const link = p.invoice_id ? d.linkTo(INVOICE, { id: p.invoice_id }) : null;
    const made = t("Draft invoice created");
    // Whoever went elsewhere is not taken away from there.
    if (!here.current)
      return d.notify(made, "ok", link ? { action: { label: t("Open"), href: link } } : undefined);
    d.notify(made, "ok");
    onClose();
    if (link) location.hash = link;
  }

  // A change of what is asked makes the preview, and what a refusal offers, stale, also when they
  // are still on their way; a message about the field itself goes too.
  const edit =
    <T,>(set: (v: T) => void, field?: Asked) =>
    (v: T) => {
      set(v);
      changes.current += 1;
      if (about.current === "preview" || (field && about.current === field)) setError("");
      setPlan(null);
      setRefusal(null);
    };

  const ready = !plan || seen === plan;
  const waiting = refusal && openTime(refusal.raw);
  const links =
    refusal && waiting && refusal.tasks.length
      ? [
          waiting.drafts > 0 && {
            label: t("Open the drafts"),
            to: entriesLink(refusal, "draft"),
          },
          waiting.waiting > 0 && {
            label: t("Open the entries waiting for approval"),
            to: entriesLink(refusal, "submitted"),
          },
        ].flatMap((l) => (l && l.to ? [{ label: l.label, to: l.to }] : []))
      : [];
  const elsewhere = refusal && unbilledPeriod(refusal.raw);

  return (
    <Dialog
      open
      size="md"
      title={t("Bill time")}
      onClose={() => !working && onClose()}
      className="sup-dialog"
      footer={
        <>
          <Button onClick={onClose} disabled={working}>
            {t("Cancel")}
          </Button>
          {plan ? (
            // One button for each preview: a press that began on the one before does not count. Until
            // it is ready it can have the focus, so that Tab finds it.
            <Button
              key={told(plan)}
              variant="primary"
              loading={working}
              aria-disabled={!ready || undefined}
              onClick={() => ready && void go(false)}
            >
              {t("Create draft invoice")}
            </Button>
          ) : (
            <Button variant="primary" loading={working} onClick={() => void go(true)}>
              {t("Preview")}
            </Button>
          )}
        </>
      }
    >
      <form
        className="sup-form prj-bill-form"
        noValidate
        onSubmit={(e) => {
          e.preventDefault();
          // A customer made from the picker of this dialog submits its own form, not this one.
          if (e.target !== e.currentTarget) return;
          if (!working && ready) void go(!plan);
        }}
      >
        {customerField && (
          <div className="field">
            <label htmlFor="bill-customer">{t("Customer")}</label>
            <RefPicker
              id="bill-customer"
              field={customerField}
              value={customer}
              onChange={edit(setCustomer, "customer")}
            />
          </div>
        )}
        <Input
          id="bill-rate"
          label={t("Hourly rate ({currency})", { currency: cur })}
          inputMode="decimal"
          value={rate}
          onChange={(e) => edit(setRate, "rate")(e.currentTarget.value)}
        />
        <div className="prj-bill-period">
          <div className="field">
            <label htmlFor="bill-from">{t("From")}</label>
            <DateInput
              field={DAY}
              value={from}
              common={{ id: "bill-from" }}
              onChange={(v) => edit(setFrom, "period")(String(v))}
            />
          </div>
          <div className="field">
            <label htmlFor="bill-to">{t("To")}</label>
            <DateInput
              field={DAY}
              value={to}
              common={{ id: "bill-to" }}
              onChange={(v) => edit(setTo, "period")(String(v))}
            />
          </div>
        </div>
        <Segmented
          label={t("Invoice lines")}
          value={per}
          onChange={edit(setPer)}
          options={[
            { value: "task", label: t("One per task") },
            { value: "entry", label: t("One per time entry") },
          ]}
        />
        {plan && (
          <div className="prj-bill-preview" aria-live="polite">
            <ul>
              {(plan.lines ?? []).map((l, i) => (
                <li key={i}>
                  <span>{l.description}</span>
                  <span className="num">{fmt.money(l.amount, cur)}</span>
                </li>
              ))}
            </ul>
            <p className="prj-bill-total">
              <span>
                {t("{count, plural, one {# entry} other {# entries}} · {hours} h", {
                  count: plan.entries ?? 0,
                  hours: plan.hours ?? "0",
                })}
              </span>
              <strong className="num">{fmt.money(plan.net ?? 0, cur)}</strong>
            </p>
            {plan.notes?.map((note, i) => (
              <p key={i} className="hint">
                {note}
              </p>
            ))}
          </div>
        )}
        <p className="hint">
          {t(
            "Approved, billable time of the period that is not billed yet becomes a draft invoice. Posting it stays a separate step.",
          )}
        </p>
        {error && (
          <p ref={message} role="alert" className="error">
            {error}
          </p>
        )}
        {links.length > 0 && (
          <p className="prj-bill-next">
            {links.map((l) => (
              <a key={l.label} className="btn small" href={l.to} onClick={onClose}>
                {l.label}
              </a>
            ))}
          </p>
        )}
        {elsewhere && (
          <p className="prj-bill-next">
            <Button
              size="sm"
              onClick={() => {
                setFrom(elsewhere.from);
                setTo(elsewhere.to);
                void go(true, elsewhere);
              }}
            >
              {elsewhere.from === elsewhere.to
                ? t("Use {day}", { day: formatDate(elsewhere.from) })
                : t("Use {from} to {to}", {
                    from: formatDate(elsewhere.from),
                    to: formatDate(elsewhere.to),
                  })}
            </Button>
          </p>
        )}
      </form>
    </Dialog>
  );
}
