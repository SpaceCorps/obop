// "Order more" on a low stock item: a draft purchase order for the product, to the vendor it was
// last ordered from, up to the reorder level. When that vendor already has an open draft for the
// same place, the line is added to it. Nothing is sent to the vendor: the order is a draft, made
// with the commands an agent runs (`purchase_order.create`, `purchase_order_line.create`).
import { useEffect, useMemo, useState } from "react";
import { fmt, getCurrency, t, useWorded } from "@obop/ui";
import { search, type FieldMeta, type Row } from "../../api.ts";
import type { RecordExtProps } from "../../extensions.ts";
import { useData } from "../../data.tsx";
import { fromEdit, toEdit, type Edit } from "../../edit.ts";
import { FieldInput } from "../../fields.tsx";
import { fieldTitle } from "../../labels.ts";
import { serverMessage } from "../../serverMessage.ts";
import { Button, Dialog, Input, Notice } from "../../ui.tsx";
import "../supply.css";

const ORDER = "purchase_order";
const LINE = "purchase_order_line";
/** The most drafts one answer holds. */
const DRAFTS = 20;

export function OrderMoreAction({ row, busy }: RecordExtProps) {
  const d = useData();
  const [open, setOpen] = useState(false);
  const may = !!d.models.get(ORDER)?.model.can_create && !!d.models.get(LINE)?.model.can_create;
  if (!may || row.below_reorder !== true || !row.product_id) return null;
  return (
    <>
      <Button icon="plus" disabled={busy} onClick={() => setOpen(true)}>
        {t("Order more")}
      </Button>
      {open && <OrderDialog item={row} onClose={() => setOpen(false)} />}
    </>
  );
}

/** What the product was last ordered from, and at what price. */
type Last = { vendor: string; price: unknown; currency: string };

async function lastOrder(token: string, product: string): Promise<Last | null> {
  const lines = await search(token, LINE, {
    filter: [{ field: "product_id", op: "eq", value: product }],
    limit: 500,
  });
  if ("error" in lines || !lines.rows.length) return null;
  const orders = await search(token, ORDER, {
    filter: [
      { field: "id", op: "in", value: lines.rows.map((l) => String(l.order_id)) },
      // A cancelled order was never bought: its vendor is not the one last ordered from.
      { field: "state", op: "ne", value: "cancelled" },
    ],
    order: [{ field: "ordered_on", dir: "desc" }],
    limit: 1,
  });
  const order = "error" in orders ? undefined : orders.rows[0];
  if (!order?.vendor_id) return null;
  return {
    vendor: String(order.vendor_id),
    price: lines.rows.find((l) => l.order_id === order.id)?.unit_price,
    currency: String(order.currency ?? ""),
  };
}

function OrderDialog({ item, onClose }: { item: Row; onClose: () => void }) {
  const d = useData();
  const meta = d.models.get(ORDER)?.model;
  const vendorField = meta?.fields.find((f) => f.name === "vendor_id");
  const placeField = meta?.fields.find((f) => f.name === "receive_location_id");
  const product = String(item.product_id);
  const onHand = Number(item.quantity ?? 0);
  const level = Number(item.reorder_level ?? 0);
  const [quantity, setQuantity] = useState(String(Math.max(1, level - onHand)));
  // Undefined until it is known.
  const [last, setLast] = useState<Last | null>();
  const [vendorEdit, setVendor] = useState<Edit | null>(null);
  const [placeEdit, setPlace] = useState<Edit | null>(null);
  const [found, setFound] = useState<{ ask: object; rows?: Row[]; error?: string } | null>(null);
  // The orders made here, as the server last showed them: a refused line must not leave one more
  // with each try.
  const [own, setOwn] = useState<Row[]>([]);
  // The order whose line the server refused: the dialog links to it.
  const [refused, setRefused] = useState<Row | null>(null);
  // The server's answer stays until the next try; what is wrong with a field, until it changes.
  const [failed, setFailed] = useWorded();
  const [invalid, setInvalid] = useState<"vendor" | "quantity" | null>(null);
  const edited = (field: "vendor" | "quantity") => setInvalid((x) => (x === field ? null : x));
  const error =
    invalid === "vendor"
      ? t("Choose a vendor")
      : invalid === "quantity"
        ? t("Enter a quantity above zero")
        : failed;
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let live = true;
    void lastOrder(d.token, product).then((l) => live && setLast(l));
    return () => {
      live = false;
    };
  }, [d.token, product]);

  const vendor = vendorEdit ?? (vendorField ? toEdit(vendorField, last?.vendor || undefined) : "");
  const place = placeEdit ?? (placeField ? toEdit(placeField, item.location_id || undefined) : "");
  const vendorId = String(vendor ?? "");
  const placeId = String(place ?? "");

  useEffect(() => setRefused(null), [vendorId, placeId]);
  // The vendor's open drafts, asked for again with the records: others may send or delete one. A
  // new `ask` each time, so that an earlier answer never counts again.
  const ask = useMemo(() => ({}), [vendorId, placeId, d.mutations]);
  useEffect(() => {
    if (!vendorId) return;
    let live = true;
    void search(d.token, ORDER, {
      filter: [
        { field: "vendor_id", op: "eq", value: vendorId },
        { field: "state", op: "eq", value: "draft" },
      ],
      order: [{ field: "number", dir: "desc" }],
      limit: DRAFTS,
    }).then((r) => {
      if (!live) return;
      if ("error" in r) return setFound({ ask, error: r.error });
      setFound({ ask, rows: r.rows });
      // What is no longer this vendor's draft is not used again, also when a later read fails. Only
      // an answer with all of them tells, and only about an order made before it was asked for.
      const gone = (o: Row) =>
        own.includes(o) && o.vendor_id === vendorId && r.rows.length < DRAFTS;
      setOwn((all) =>
        all.flatMap((o) => r.rows.find((now) => now.id === o.id) ?? (gone(o) ? [] : o)),
      );
    });
    return () => {
      live = false;
    };
  }, [d.token, vendorId, ask]);
  const answer = vendorId && found?.ask === ask ? found : null;
  const reading = last === undefined || (!!vendorId && !answer);
  // The one for the same place (or without a place yet) takes the line: first the one made here,
  // which is also known when they can't be read.
  const drafts = answer?.rows ?? own.filter((o) => o.vendor_id === vendorId);
  const here = drafts.filter((o) => (o.receive_location_id || placeId) === placeId);
  const draft = reading
    ? undefined
    : (here.find((o) => own.some((mine) => mine.id === o.id)) ?? here[0]);

  async function submit() {
    if (busy || reading) return;
    setFailed("");
    setInvalid(null);
    const need = (f: FieldMeta | undefined, v: Edit) =>
      f ? fromEdit({ ...f, required: true }, v) : null;
    const who = need(vendorField, vendor);
    if (!who || "error" in who) {
      setInvalid("vendor");
      return;
    }
    const n = /^\d+$/.test(quantity.trim()) ? Number(quantity.trim()) : 0;
    if (n <= 0) {
      setInvalid("quantity");
      return;
    }
    setBusy(true);
    setRefused(null);
    const known = last?.vendor === who.value ? last : null;
    const fail = (m: string) => {
      setBusy(false);
      setFailed(() => serverMessage(m));
      // The draft may be gone: it is looked for again before the next try.
      void d.changed(ORDER);
    };
    let order = draft;
    if (!order) {
      const made = await d.run(`${ORDER}.create`, {
        vendor_id: who.value,
        ...(placeId ? { receive_location_id: placeId } : {}),
        ...(known?.currency ? { currency: known.currency } : {}),
      });
      if (made.kind === "error") return fail(made.message);
      if (made.kind === "approval") {
        d.notify(t("The order was proposed and waits for approval."), "info");
        return onClose();
      }
      order = made.value as Row;
      const first = order;
      setOwn((all) => [first, ...all]);
    }
    // The last price holds for the same vendor and currency; else the server fills the cost.
    const money = (currency: unknown) => currency || getCurrency();
    const sameMoney = money(order.currency) === money(known?.currency);
    const line = await d.run(`${LINE}.create`, {
      order_id: order.id,
      product_id: product,
      quantity: n,
      ...(known?.price != null && sameMoney ? { unit_price: known.price } : {}),
    });
    if (line.kind === "error") {
      setRefused(order);
      // A refusal that names the order is about the order: it is gone, or takes no more lines.
      const { id } = order;
      if (line.message.includes(String(id))) setOwn((all) => all.filter((o) => o.id !== id));
      return fail(line.message);
    }
    const number = String(order.number ?? "");
    const href = d.linkTo(ORDER, { id: order.id });
    d.notify(
      t("{product} × {quantity} is on the draft order {order}", {
        product: d.refText("product", product),
        quantity: fmt.integer(n),
        order: number,
      }),
      "ok",
      href ? { action: { label: t("Open {name}", { name: number }), href } } : undefined,
    );
    onClose();
  }

  // The dialog has no price box: a line refused for one is added on the order itself.
  const toRefused = refused && d.linkTo(ORDER, { id: refused.id });

  return (
    <Dialog
      title={t("Order more")}
      size="sm"
      onClose={busy ? () => {} : onClose}
      className="sup-dialog"
      footer={
        <>
          <Button disabled={busy} onClick={onClose}>
            {t("Cancel")}
          </Button>
          <Button
            variant="primary"
            loading={busy}
            aria-disabled={reading || undefined}
            onClick={() => void submit()}
          >
            {draft ? t("Add to draft order") : t("Create draft order")}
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
        <p className="sup-what">
          <strong>{d.refText("product", product)}</strong>
          <span className="hint">
            {t("{count} on hand, reorder level {level}", {
              count: fmt.integer(onHand),
              level: fmt.integer(level),
            })}
          </span>
        </p>
        {vendorField && (
          <div className="field">
            <label className="flabel" htmlFor="om-vendor">
              {fieldTitle(vendorField)}
            </label>
            <FieldInput
              field={vendorField}
              id="om-vendor"
              value={vendor}
              onChange={(v) => {
                setVendor(v);
                edited("vendor");
              }}
            />
          </div>
        )}
        <Input
          id="om-qty"
          label={t("Quantity")}
          inputMode="numeric"
          value={quantity}
          onChange={(e) => {
            setQuantity(e.currentTarget.value);
            edited("quantity");
          }}
          onFocus={(e) => e.currentTarget.select()}
        />
        {placeField && (
          <div className="field">
            <label className="flabel" htmlFor="om-place">
              {fieldTitle(placeField)}
            </label>
            <FieldInput field={placeField} id="om-place" value={place} onChange={setPlace} />
          </div>
        )}
        {answer?.error !== undefined && (
          <Notice tone="warning" title={t("Could not load records")}>
            {serverMessage(answer.error)}
          </Notice>
        )}
        <p className="hint">
          {reading
            ? t("Loading…")
            : draft
              ? t("The line is added to the open draft {order}.", {
                  order: String(draft.number ?? ""),
                })
              : t("A new draft order is made. Nothing is sent to the vendor.")}
        </p>
        {error && (
          <p role="alert" className="error">
            {error}
          </p>
        )}
        {toRefused && (
          <a href={toRefused} onClick={onClose}>
            {t("Open {name}", { name: String(refused.number ?? "") })}
          </a>
        )}
      </form>
    </Dialog>
  );
}
