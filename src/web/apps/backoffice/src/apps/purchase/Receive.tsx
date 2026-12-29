// Receiving a confirmed purchase order: the lines with what was ordered and what arrived, the
// location the goods go to, and one button. It runs the commands an agent runs, in order:
// `purchase_order.update` (the location, on its own), `purchase_order_line.update` (the units that
// arrived, where they differ), `purchase_order.receive` (one draft move per line, with the order
// number as its source document), then `inventory_move.validate` for each receipt of the order when
// the person may validate, so the goods are in stock when the dialog closes. The day they arrived is
// written on the receipts, so goods booked later keep it. Receiving closes the order, so a short
// delivery says so and offers a new draft order for the missing units.
import { useEffect, useMemo, useState } from "react";
import { Checkbox, fmt, t, useWorded, type Wording } from "@obop/ui";
import { getTime, search, type FieldMeta, type Row } from "../../api.ts";
import type { RecordExtProps } from "../../extensions.ts";
import { useData, useRows } from "../../data.tsx";
import { toEdit, fromEdit, type Edit } from "../../edit.ts";
import { FieldInput } from "../../fields.tsx";
import { todayIn } from "../../filters.ts";
import { fieldTitle } from "../../labels.ts";
import { serverMessage } from "../../serverMessage.ts";
import { Button, Dialog, Icon } from "../../ui.tsx";
import {
  firstLocation,
  LOCATION,
  mayValidate,
  MOVE,
  movesLink,
  settleMoves,
} from "../inventory/moves.ts";
import "../supply.css";

export const ORDER = "purchase_order";
const LINE = "purchase_order_line";
const RECEIVE = `${ORDER}.receive`;

/** The "Receive goods" button of a confirmed order (it replaces the generic Receive). */
export function ReceiveAction({ model, row, busy }: RecordExtProps) {
  const [open, setOpen] = useState(false);
  const may = model.actions.some((a) => a.id === RECEIVE);
  if (!may || row.state !== "confirmed") return null;
  return (
    <>
      <Button variant="primary" icon="download" disabled={busy} onClick={() => setOpen(true)}>
        {t("Receive goods")}
      </Button>
      {open && <ReceiveDialog order={row} onClose={() => setOpen(false)} />}
    </>
  );
}

type Line = { row: Row; arrived: string };

function ReceiveDialog({ order, onClose }: { order: Row; onClose: () => void }) {
  const d = useData();
  const orderMeta = d.models.get(ORDER)?.model;
  const move = d.models.get(MOVE)?.model;
  const { rows: locations } = useRows(LOCATION);
  const locField = orderMeta?.fields.find((f) => f.name === "receive_location_id") as
    | FieldMeta
    | undefined;
  const [lines, setLines] = useState<Line[] | null>(null);
  const [loc, setLoc] = useState<Edit | null>(null);
  const dayField = move?.fields.find((f) => f.name === "done_on");
  const today = todayIn(getTime().zone);
  const [day, setDay] = useState<Edit | null>(null);
  const [again, setAgain] = useState(true);
  const mayOrder = !!orderMeta?.can_create && !!d.models.get(LINE)?.model.can_create;
  const [error, setError] = useWorded();
  // What is wrong with one field (a line's id, "location" or "day"): it goes once that field
  // changes. `error` is the server's and stays until the next try.
  const [invalid, setInvalid] = useState<{ field: string; word: Wording } | null>(null);
  const edited = (field: string) => setInvalid((x) => (x?.field === field ? null : x));
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let live = true;
    void search(d.token, LINE, {
      filter: [{ field: "order_id", op: "eq", value: order.id }],
      limit: 500,
    }).then((r) => {
      if (!live) return;
      if ("error" in r) setError(() => serverMessage(r.error));
      else
        setLines(
          r.rows.map((row) => ({
            row,
            arrived: String(row.received_quantity ?? row.quantity ?? ""),
          })),
        );
    });
    return () => {
      live = false;
    };
  }, [d.token, order.id]);

  const fallbackLoc =
    String(order.receive_location_id ?? "") || firstLocation(locations, "receiving");
  const location = loc ?? (locField ? toEdit(locField, fallbackLoc || undefined) : "");
  const arrivedOn = day ?? (dayField ? toEdit(dayField, today) : "");
  const total = useMemo(
    () => (lines ?? []).reduce((n, l) => n + (/^\d+$/.test(l.arrived) ? Number(l.arrived) : 0), 0),
    [lines],
  );
  const short = useMemo(
    () =>
      (lines ?? []).flatMap((l) => {
        const gone = /^\d+$/.test(l.arrived) ? Number(l.row.quantity ?? 0) - Number(l.arrived) : 0;
        return gone > 0 ? [{ row: l.row, units: gone }] : [];
      }),
    [lines],
  );
  const missing = short.reduce((n, l) => n + l.units, 0);

  /** A draft order for what did not arrive, for the same vendor at the same prices. */
  async function orderAgain(number: string, where: unknown) {
    const made = await d.run(`${ORDER}.create`, {
      vendor_id: order.vendor_id,
      ...(order.currency ? { currency: order.currency } : {}),
      ...(where ? { receive_location_id: where } : {}),
      notes: t("Rest of {order}", { order: number }),
    });
    if (made.kind !== "ok") return made;
    const next = made.value as Row;
    for (const l of short) {
      const line = await d.run(`${LINE}.create`, {
        order_id: next.id,
        product_id: l.row.product_id,
        ...(l.row.description ? { description: l.row.description } : {}),
        quantity: l.units,
        unit_price: l.row.unit_price,
      });
      if (line.kind !== "ok") return line;
    }
    return made;
  }

  async function submit() {
    if (!lines) return;
    setError("");
    setInvalid(null);
    const bad = lines.find((l) => !/^\d+$/.test(l.arrived.trim()));
    if (bad) {
      setInvalid({
        field: bad.row.id,
        word: () => t("Enter the units that arrived for every line (0 when none did)"),
      });
      return;
    }
    const where = locField ? fromEdit({ ...locField, required: true }, location) : null;
    if (!where || "error" in where) {
      setInvalid({ field: "location", word: () => t("Choose where the goods are received") });
      return;
    }
    const when = dayField ? fromEdit({ ...dayField, required: true }, arrivedOn) : null;
    if (when && "error" in when) {
      setInvalid({ field: "day", word: () => when.error });
      return;
    }
    const arrived = when ? String(when.value) : undefined;
    if (arrived && arrived > today) {
      setInvalid({ field: "day", word: () => t("The goods cannot have arrived after today") });
      return;
    }
    setBusy(true);
    const fail = (m: string) => {
      setBusy(false);
      setError(() => serverMessage(m));
    };
    // The location first, in its own call (a state move is never mixed with other edits).
    if (where.value !== (order.receive_location_id ?? null)) {
      const r = await d.run(`${ORDER}.update`, { id: order.id, receive_location_id: where.value });
      if (r.kind === "error") return fail(r.message);
    }
    for (const l of lines) {
      const arrived = Number(l.arrived.trim());
      const ordered = Number(l.row.quantity ?? 0);
      const stored = l.row.received_quantity;
      const want = arrived === ordered ? null : arrived;
      if ((stored ?? null) === want) continue;
      const r = await d.run(`${LINE}.update`, { id: l.row.id, received_quantity: want });
      if (r.kind === "error") return fail(r.message);
    }
    const r = await d.run(RECEIVE, { id: order.id });
    if (r.kind === "error") return fail(r.message);
    if (r.kind === "approval") {
      setBusy(false);
      d.notify(t("Receiving was proposed and waits for approval."), "info");
      onClose();
      return;
    }
    // The moves the receipt made: validated now when the person may, else left for a manager.
    const { waiting, unread } = await settleMoves(
      d.run,
      d.token,
      move,
      String(order.number ?? ""),
      "receipt",
      arrived,
    );
    await d.changed(MOVE);
    const number = String(order.number ?? "");
    const rest = again && mayOrder && short.length ? await orderAgain(number, where.value) : null;
    setBusy(false);
    const href = movesLink(d.linkTo, number);
    const next = rest?.kind === "ok" ? (rest.value as Row) : null;
    const inStock = !unread && waiting === 0;
    if (unread)
      d.notify(
        t("{order} received; its stock moves could not be read, open them to validate.", {
          order: number,
        }),
        "error",
        href ? { action: { label: t("Stock moves"), href } } : undefined,
      );
    else if (!inStock || !next)
      d.notify(
        waiting === 0
          ? t("{order} received: {count} units in stock", {
              order: number,
              count: fmt.integer(total),
            })
          : t("{order} received: {count} stock moves wait for a stock manager", {
              order: number,
              count: String(waiting),
            }),
        waiting === 0 ? "ok" : "info",
      );
    if (next) {
      const to = d.linkTo(ORDER, { id: next.id });
      const name = String(next.number ?? "");
      d.notify(
        inStock
          ? t("{order} received: {count} units in stock. The rest is ordered again on {next}.", {
              order: number,
              count: fmt.integer(total),
              next: name,
            })
          : t("The missing units of {order} are ordered again on {next}.", {
              order: number,
              next: name,
            }),
        "ok",
        to ? { action: { label: t("Open {name}", { name }), href: to } } : undefined,
      );
    } else if (rest?.kind === "error")
      d.notify(
        t("The missing units could not be ordered: {reason}", {
          reason: serverMessage(rest.message),
        }),
        "error",
      );
    onClose();
  }

  return (
    <Dialog
      title={t("Receive {order}", { order: String(order.number ?? "") })}
      onClose={onClose}
      className="sup-dialog sup-receive"
      footer={
        <>
          <Button onClick={onClose}>{t("Cancel")}</Button>
          <Button
            variant="primary"
            loading={busy}
            disabled={!lines?.length}
            onClick={() => void submit()}
          >
            {t("Receive {count} units", { count: fmt.integer(total) })}
          </Button>
        </>
      }
    >
      <form
        className="sup-form"
        noValidate
        onSubmit={(e) => {
          e.preventDefault();
          if (e.target !== e.currentTarget) return;
          void submit();
        }}
      >
        <p className="hint">
          {t("Check what arrived. Change a number when fewer or more units came.")}
        </p>
        {lines === null && !error ? (
          <p className="hint" aria-busy="true">
            {t("Loading")}
          </p>
        ) : (
          <ul className="sup-lines" aria-label={t("Lines")}>
            {(lines ?? []).map((l, i) => {
              const ordered = Number(l.row.quantity ?? 0);
              const n = /^\d+$/.test(l.arrived) ? Number(l.arrived) : null;
              const id = `rcv-${l.row.id}`;
              const set = (v: string) => {
                setLines((x) => x!.map((y, j) => (j === i ? { ...y, arrived: v } : y)));
                edited(l.row.id);
              };
              return (
                <li key={l.row.id} className="sup-line">
                  <label className="sup-line-name" htmlFor={id}>
                    <strong>{d.refText("product", String(l.row.product_id ?? ""))}</strong>
                    <span className="hint">
                      {t("Ordered {count}", { count: fmt.integer(ordered) })}
                      {n !== null && n !== ordered && (
                        <>
                          {" · "}
                          <span className={n < ordered ? "sup-down" : "sup-up"}>
                            {n < ordered
                              ? t("{count} short", { count: fmt.integer(ordered - n) })
                              : t("{count} extra", { count: fmt.integer(n - ordered) })}
                          </span>
                        </>
                      )}
                    </span>
                  </label>
                  <div className="sup-stepper">
                    <button
                      type="button"
                      className="icon-btn"
                      aria-label={t("One less")}
                      disabled={!n}
                      onClick={() => set(String(Math.max(0, (n ?? 0) - 1)))}
                    >
                      <Icon name="minus" size={18} />
                    </button>
                    <input
                      id={id}
                      className="input"
                      inputMode="numeric"
                      value={l.arrived}
                      aria-invalid={n === null || undefined}
                      onFocus={(e) => e.currentTarget.select()}
                      onChange={(e) => set(e.currentTarget.value.trim())}
                    />
                    <button
                      type="button"
                      className="icon-btn"
                      aria-label={t("One more")}
                      onClick={() => set(String((n ?? 0) + 1))}
                    >
                      <Icon name="plus" size={18} />
                    </button>
                  </div>
                </li>
              );
            })}
          </ul>
        )}
        {locField && (
          <div className="field">
            <label className="flabel" htmlFor="rcv-loc">
              {fieldTitle(locField)}
            </label>
            <FieldInput
              field={locField}
              id="rcv-loc"
              value={location}
              onChange={(v) => {
                setLoc(v);
                edited("location");
              }}
            />
          </div>
        )}
        {dayField && (
          <div className="field">
            <label className="flabel" htmlFor="rcv-day">
              {t("Arrived on")}
            </label>
            <FieldInput
              field={dayField}
              id="rcv-day"
              value={arrivedOn}
              onChange={(v) => {
                setDay(v);
                edited("day");
              }}
            />
          </div>
        )}
        {missing > 0 && (
          <div className="sup-closes">
            <p>
              {t(
                "{count, plural, one {# unit is missing. Receiving closes this order.} other {# units are missing. Receiving closes this order.}}",
                { count: missing },
              )}
            </p>
            {mayOrder && (
              <Checkbox
                label={t(
                  "{count, plural, one {Order the missing # unit again} other {Order the missing # units again}}",
                  { count: missing },
                )}
                checked={again}
                onChange={(e) => setAgain(e.currentTarget.checked)}
              />
            )}
          </div>
        )}
        <p className="hint">
          {mayValidate(move)
            ? t("The goods are in stock as soon as you receive them.")
            : t("A stock move is made per line; a stock manager validates them.")}
        </p>
        {(invalid || error) && (
          <p role="alert" className="error">
            {invalid?.word() ?? error}
          </p>
        )}
      </form>
    </Dialog>
  );
}
