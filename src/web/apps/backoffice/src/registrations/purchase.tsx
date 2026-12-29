// Purchase: a confirmed order is received through "Receive goods" (the units that arrived per line,
// the location, and validation of the stock moves), and an order shows its receipts, with what was
// ordered beside what arrived when the delivery was short. "Print" prints it for the vendor
// (apps/purchase/OrderPrint.tsx), as a request for quotation until it is confirmed.
import { useEffect, useState } from "react";
import { fmt, t } from "@obop/ui";
import { search, type Row } from "../api.ts";
import { useData } from "../data.tsx";
import { registerRecordExtension, type RecordExtProps } from "../extensions.ts";
import { ORDER, ReceiveAction } from "../apps/purchase/Receive.tsx";
import { OrderDocument, PrintOrder } from "../apps/purchase/OrderPrint.tsx";
import { SourceMoves } from "../apps/inventory/SourceMoves.tsx";

/** The units ordered and arrived over the order's lines; null until they are read. */
function useUnits(order: Row): { ordered: number; arrived: number } | null {
  const d = useData();
  const [units, setUnits] = useState<{ ordered: number; arrived: number } | null>(null);
  const read = order.state === "received";
  useEffect(() => {
    if (!read) return;
    let live = true;
    void search(d.token, "purchase_order_line", {
      filter: [{ field: "order_id", op: "eq", value: order.id }],
      limit: 500,
    }).then((r) => {
      if (!live || "error" in r) return;
      const sum = (of: (l: Row) => unknown) => r.rows.reduce((n, l) => n + Number(of(l) ?? 0), 0);
      setUnits({
        ordered: sum((l) => l.quantity),
        arrived: sum((l) => l.received_quantity ?? l.quantity),
      });
    });
    return () => {
      live = false;
    };
  }, [d.token, order.id, read, d.mutations]);
  return units;
}

function Receipts({ row }: RecordExtProps) {
  const units = useUnits(row);
  if (row.state !== "received") return null;
  return (
    <SourceMoves
      origin={String(row.number ?? "")}
      kind="receipt"
      doneText={(done) =>
        units && units.arrived < units.ordered
          ? t("{received} of {ordered} units received, {missing} missing", {
              received: fmt.integer(units.arrived),
              ordered: fmt.integer(units.ordered),
              missing: fmt.integer(units.ordered - units.arrived),
            })
          : t("{count} units received into stock", { count: done })
      }
      linkText={(count) => t("Receipts ({count})", { count })}
    />
  );
}

/** Who goes on with a sent order, for someone who may not confirm it (U136). */
function WhoConfirms({ model, row }: RecordExtProps) {
  if (row.state !== "sent" || model.actions.some((a) => a.id === `${ORDER}.confirm`)) return null;
  return <p className="hint rec-note">{t("A purchase manager confirms this order.")}</p>;
}

registerRecordExtension(ORDER, {
  actions: [ReceiveAction, PrintOrder],
  // The receipts first (Receive.test.tsx reads it so), then who goes on and the printable document.
  panels: [Receipts, WhoConfirms, OrderDocument],
  overrides: [`${ORDER}.receive`],
  // Receiving asks what arrived, line by line.
  oneAtATime: [`${ORDER}.receive`],
});
