// What a manufacturing order needs: its components against the stock at its production location,
// marked when short, and, while it has none, one button that copies them from the bill of
// materials scaled to the order's quantity (`manufacturing_order_line.bulk_create`, the call an
// agent makes, with the bill's lines as the source key, so a repeat adds nothing). Where the
// lines give another number than the bill of materials times the order's quantity (the quantity
// was changed after they were added), it says so, offers the bill's figures, and Finish asks.
// Finishing the order moves the stock (the package's `finish` effects).
import { useEffect, useState } from "react";
import { fmt, t, useWorded } from "@obop/ui";
import { aggregate, search, type Row } from "../../api.ts";
import type { RecordExtProps } from "../../extensions.ts";
import { useData } from "../../data.tsx";
import { actionConfirm } from "../../labels.ts";
import { serverMessage } from "../../serverMessage.ts";
import { Button, Icon } from "../../ui.tsx";
import { MOVE, movesLink, settleMoves } from "../inventory/moves.ts";
import "../supply.css";

export const MO = "manufacturing_order";
const LINE = "manufacturing_order_line";
const BOM = "manufacturing_bom";
const BOM_LINE = "manufacturing_bom_line";

/** `onHand` is null when it is not known: no location, or stock the person or the page cannot read. */
type Need = { component: string; needed: number; onHand: number | null };
/** A component the order uses another number of than the bill of materials gives for it. */
type Differs = { component: string; used: number; planned: number };
type Read = { needs: Need[]; differs: Differs[]; lines: Row[] };
/** The bill of materials of an order: its lines, the units one run makes and the units of each
 * component the order's quantity takes. */
type Bill = { lines: Row[]; perRun: number; planned: Map<string, number> };

/** Units of a component for `qty` units of product, when one run of `perRun` uses `uses`. */
export const scaled = (uses: number, qty: number, perRun: number): number =>
  Math.ceil((uses * qty) / Math.max(1, perRun));

async function billOf(token: string, row: Row): Promise<Bill | { error: string }> {
  const bom = await search(token, BOM, {
    filter: [{ field: "id", op: "eq", value: row.bom_id }],
    limit: 1,
  });
  if ("error" in bom) return { error: bom.error };
  const parts = await search(token, BOM_LINE, {
    filter: [{ field: "bom_id", op: "eq", value: row.bom_id }],
    limit: 500,
  });
  if ("error" in parts) return { error: parts.error };
  const perRun = Number((bom.rows[0] as Row | undefined)?.quantity ?? 1);
  const qty = Number(row.quantity ?? 0);
  const planned = new Map<string, number>();
  for (const l of parts.rows) {
    const c = String(l.component_id);
    planned.set(c, (planned.get(c) ?? 0) + scaled(Number(l.quantity ?? 0), qty, perRun));
  }
  return { lines: parts.rows, perRun, planned };
}

/**
 * The components of order `row` summed per product, against the units on hand at its production
 * location and, while the order is open, against its bill of materials; null when the lines cannot
 * be read.
 */
export async function needsOf(token: string, withStock: boolean, row: Row): Promise<Read | null> {
  const location = String(row.location_id ?? "");
  const lines = await search(token, LINE, {
    filter: [{ field: "order_id", op: "eq", value: row.id }],
    limit: 500,
  });
  if ("error" in lines) return null;
  const by = new Map<string, number>();
  for (const l of lines.rows)
    by.set(String(l.component_id), (by.get(String(l.component_id)) ?? 0) + Number(l.quantity ?? 0));
  let stock: Map<string, number> | null = null;
  if (location && by.size && withStock) {
    const a = await aggregate(token, "inventory_item", {
      filter: [
        { field: "location_id", op: "eq", value: location },
        { field: "product_id", op: "in", value: [...by.keys()] },
      ],
      group_by: [{ field: "product_id" }],
      measures: [{ op: "sum", field: "quantity" }],
    });
    if (!("error" in a))
      stock = new Map(
        a.groups.map((g) => [String(g.key.product_id), Number(g.measures["sum:quantity"] ?? 0)]),
      );
  }
  const needs = [...by].map(([component, needed]) => ({
    component,
    needed,
    onHand: stock ? (stock.get(component) ?? 0) : null,
  }));
  const open = row.state !== "done" && row.state !== "cancelled";
  const bill = open && row.bom_id && by.size ? await billOf(token, row) : null;
  const differs =
    bill && !("error" in bill)
      ? [...bill.planned]
          .filter(([component, planned]) => (by.get(component) ?? 0) !== planned)
          .map(([component, planned]) => ({ component, used: by.get(component) ?? 0, planned }))
      : [];
  return { needs, differs, lines: lines.rows };
}

/** The components there are fewer of at the production location than the order uses. */
const shortOf = (needs: readonly Need[]) =>
  needs.filter((n) => n.onHand !== null && n.onHand < n.needed);

export function Components({ row, fields, value }: RecordExtProps) {
  const d = useData();
  const [read, setRead] = useState<Read | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useWorded();
  /** The bill of materials that was found to have no components. */
  const [emptyBill, setEmptyBill] = useState<unknown>(null);
  const location = String(row.location_id ?? "");
  const open = row.state !== "done" && row.state !== "cancelled";
  const lineMeta = d.models.get(LINE)?.model;
  const canFill = open && !!lineMeta?.can_create && !!row.bom_id;
  const withStock = d.models.has("inventory_item");
  // The bill of materials as the form holds it, so the message goes before the order is saved.
  const bomField = fields.find((f) => f.name === "bom_id");
  const chosen = bomField && value ? value(bomField) : row.bom_id;
  useEffect(() => setEmptyBill(null), [row.id, chosen]);

  useEffect(() => {
    let live = true;
    void needsOf(d.token, withStock, row).then((n) => {
      if (live && n) setRead(n);
    });
    return () => {
      live = false;
    };
  }, [d.token, row.id, row.quantity, row.bom_id, location, d.mutations, withStock]);

  /** After a write: the button stays busy until the new lines are on the screen. */
  async function reread() {
    await d.changed(LINE);
    const n = await needsOf(d.token, withStock, row);
    if (n) setRead(n);
    setBusy(false);
  }

  const fail = (m: string) => {
    setBusy(false);
    setError(() => serverMessage(m));
  };

  async function fill() {
    setBusy(true);
    setError("");
    setEmptyBill(null);
    const bill = await billOf(d.token, row);
    if ("error" in bill) return fail(bill.error);
    const qty = Number(row.quantity ?? 0);
    const rows = bill.lines.map((p) => ({
      order_id: row.id,
      component_id: p.component_id,
      quantity: scaled(Number(p.quantity ?? 0), qty, bill.perRun),
    }));
    if (!rows.length) {
      setBusy(false);
      setEmptyBill(row.bom_id);
      return;
    }
    // One key per line of the bill: a second click, a second tab or a colleague adds nothing.
    const r = await d.run(`${LINE}.bulk_create`, {
      rows,
      mode: "all_or_nothing",
      source: { system: "manufacturing_bom", table: row.id, ids: bill.lines.map((p) => p.id) },
    });
    if (r.kind === "error") return fail(r.message);
    const made = Number((r.kind === "ok" ? (r.value as { created?: number }) : {}).created ?? 0);
    await reread();
    if (made) d.notify(t("{count} components added", { count: String(made) }), "ok");
  }

  /** Give each component of the bill the units it takes for the order's quantity. */
  async function useBill() {
    setBusy(true);
    setError("");
    setEmptyBill(null);
    const bill = await billOf(d.token, row);
    if ("error" in bill) return fail(bill.error);
    const lines = read?.lines ?? [];
    const missing = [];
    for (const [component, planned] of bill.planned) {
      const [first, ...more] = lines.filter((l) => String(l.component_id) === component);
      if (!first) {
        missing.push({ order_id: row.id, component_id: component, quantity: planned });
        continue;
      }
      if (Number(first.quantity ?? 0) !== planned) {
        const r = await d.run(`${LINE}.update`, { id: first.id, quantity: planned });
        if (r.kind === "error") return fail(r.message);
      }
      for (const extra of more) {
        const r = await d.run(`${LINE}.delete`, { id: extra.id });
        if (r.kind === "error") return fail(r.message);
      }
    }
    if (missing.length) {
      const r = await d.run(`${LINE}.bulk_create`, { rows: missing, mode: "all_or_nothing" });
      if (r.kind === "error") return fail(r.message);
    }
    await reread();
  }

  if (read === null) return null;
  const { needs, differs } = read;
  const short = shortOf(needs);
  const unknown = !!location && needs.some((n) => n.onHand === null);
  const message =
    emptyBill && emptyBill === row.bom_id
      ? t("The bill of materials has no components yet.")
      : error;
  if (unknown && !differs.length && !message) return null;
  return (
    <section className="sup-avail" aria-label={t("Components")}>
      {needs.length === 0 ? (
        <div className="sup-avail-empty">
          <p className="hint">
            {location
              ? t("No components yet: finishing the order would add the product without using any.")
              : t(
                  "Add the components and a production location, and finishing the order moves the stock.",
                )}
          </p>
          {canFill && (
            <Button icon="plus" loading={busy} onClick={() => void fill()}>
              {t("Add components from the bill of materials")}
            </Button>
          )}
        </div>
      ) : !location ? (
        <p className="sup-note">
          <Icon name="info" size={16} />
          {t(
            "Choose a production location: finishing the order then takes the components from there and puts the product there.",
          )}
        </p>
      ) : unknown ? null : short.length === 0 ? (
        <p className="sup-note sup-ok">
          <Icon name="check-circle" size={16} />
          {t("All {count} components are in stock at {location}.", {
            count: String(needs.length),
            location: d.refText("inventory_location", location),
          })}
        </p>
      ) : (
        <>
          <p className="sup-note sup-short">
            <Icon name="warning" size={16} />
            {t("{count} of {total} components are short at {location}.", {
              count: String(short.length),
              total: String(needs.length),
              location: d.refText("inventory_location", location),
            })}
          </p>
          <ul className="sup-shortlist">
            {short.map((n) => (
              <li key={n.component}>
                <span>{d.refText("product", n.component)}</span>
                <span className="hint">
                  {t("needs {needed}, has {have}", {
                    needed: fmt.integer(n.needed),
                    have: fmt.integer(n.onHand ?? 0),
                  })}
                </span>
              </li>
            ))}
          </ul>
        </>
      )}
      {differs.length > 0 && (
        <>
          <p className="sup-note sup-short">
            <Icon name="warning" size={16} />
            {t("The components differ from the bill of materials for {count} units.", {
              count: fmt.integer(Number(row.quantity ?? 0)),
            })}
          </p>
          <ul className="sup-shortlist">
            {differs.map((x) => (
              <li key={x.component}>
                <span>{d.refText("product", x.component)}</span>
                <span className="hint">
                  {t("{used} on the order, {planned} by the bill", {
                    used: fmt.integer(x.used),
                    planned: fmt.integer(x.planned),
                  })}
                </span>
              </li>
            ))}
          </ul>
          {canFill && !!lineMeta?.can_update && (
            <Button size="sm" loading={busy} onClick={() => void useBill()}>
              {t("Use the bill of materials")}
            </Button>
          )}
        </>
      )}
      {message && (
        <p role="alert" className="error">
          {message}
        </p>
      )}
    </section>
  );
}

/**
 * "Finish" of an order in progress: the package's confirm, then `manufacturing_order.finish`
 * (which makes the production moves), then the moves are validated when the person may, so the
 * stock is right when the order is done.
 */
export function FinishAction({ model, row, busy }: RecordExtProps) {
  const d = useData();
  const [running, setRunning] = useState(false);
  const finish = model.actions.find((a) => a.id === `${MO}.finish`);
  if (!finish || row.state !== "in_progress") return null;
  async function run() {
    // Short components make the stock at the production location go below zero: say which.
    setRunning(true);
    const now = await needsOf(d.token, d.models.has("inventory_item"), row);
    setRunning(false);
    const short = shortOf(now?.needs ?? []);
    const at = d.refText("inventory_location", String(row.location_id ?? ""));
    const shortText =
      short.length === 1
        ? t(
            "{name} is short at {location}. Finishing leaves the stock there below zero. Finish anyway?",
            { name: d.refText("product", short[0]!.component), location: at },
          )
        : short.length
          ? t(
              "{count} components are short at {location}. Finishing leaves the stock there below zero. Finish anyway?",
              { count: String(short.length), location: at },
            )
          : "";
    const differsText = now?.differs.length
      ? t("The components differ from the bill of materials for {count} units.", {
          count: fmt.integer(Number(row.quantity ?? 0)),
        })
      : "";
    const question = shortText || actionConfirm(finish!) || t("Mark production as finished?");
    const ok = await d.confirm(
      differsText ? `${differsText} ${question}` : question,
      short.length || differsText ? t("Finish anyway") : t("Finish"),
      t("Cancel"),
    );
    if (!ok) return;
    setRunning(true);
    const r = await d.run(`${MO}.finish`, { id: row.id });
    if (r.kind !== "ok") {
      setRunning(false);
      d.notify(
        r.kind === "approval"
          ? t("Finishing was proposed and waits for approval.")
          : serverMessage(r.message),
        r.kind === "approval" ? "info" : "error",
      );
      return;
    }
    const { done, waiting, unread } = await settleMoves(
      d.run,
      d.token,
      d.models.get(MOVE)?.model,
      String(row.number ?? ""),
      "production",
    );
    await d.changed(MOVE);
    setRunning(false);
    if (unread) {
      const href = movesLink(d.linkTo, String(row.number ?? ""));
      d.notify(
        t("Production finished; its stock moves could not be read, open them to validate."),
        "error",
        href ? { action: { label: t("Stock moves"), href } } : undefined,
      );
      return;
    }
    // An order from before 0.3.0 may have no location or components: then nothing moved.
    d.notify(
      done + waiting === 0
        ? t("Production finished; no stock moved (the order has no location or components)")
        : waiting === 0
          ? t("Production finished; stock updated")
          : t("Production finished; {count} stock moves wait for a stock manager", {
              count: String(waiting),
            }),
      waiting === 0 && done > 0 ? "ok" : "info",
    );
  }
  return (
    <Button
      variant="primary"
      icon="check"
      loading={running}
      disabled={busy}
      onClick={() => void run()}
    >
      {t("Finish")}
    </Button>
  );
}
