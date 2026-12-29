// A saved sale printed again: the receipt the register hands out, put together from the sale's
// lines and payments (U011). The cash handed over and the change are not stored, so a reprint
// shows what was paid. The cashier is the session's, the VAT the server's per line.
import { useEffect, useState } from "react";
import { Button, t } from "@obop/ui";
import { call, type Row } from "../../api.ts";
import { useData } from "../../data.tsx";
import type { RecordExtProps } from "../../extensions.ts";
import { PrintSheet } from "../sales/PrintSheet.tsx";
import { vatByRate, type Method } from "./cart.ts";
import { ReceiptBody } from "./PosTerminal.tsx";

const str = (v: unknown) => (typeof v === "string" ? v : "");
const num = (v: unknown) => (typeof v === "number" && Number.isFinite(v) ? v : 0);

/** The sales a receipt was handed out for. */
const SOLD = new Set(["paid", "refunded"]);

export function ReceiptReprint({ row, busy }: RecordExtProps) {
  return SOLD.has(str(row.state)) ? <Reprint row={row} busy={busy} /> : null;
}

function Reprint({ row, busy }: { row: Row; busy: boolean }) {
  const d = useData();
  const [loaded, setLoaded] = useState<{
    lines: Row[];
    payments: Row[];
    config?: Row;
    cashier: string;
  } | null>(null);
  useEffect(() => {
    let live = true;
    const of = async (model: string) => {
      const r = await call(d.token, `${model}.search`, {
        filter: [{ field: "order_id", op: "eq", value: row.id }],
        limit: 500,
      });
      return r.kind === "ok" ? (r.value as { rows: Row[] }).rows : null;
    };
    const get = async (model: string, id: string) => {
      if (!id) return undefined;
      const r = await call(d.token, `${model}.get`, { id });
      return r.kind === "ok" ? (r.value as Row) : undefined;
    };
    void (async () => {
      const [lines, payments, session] = await Promise.all([
        of("pos_order_line"),
        of("pos_payment"),
        get("pos_session", str(row.session_id)),
      ]);
      const config = await get("pos_config", str(session?.config_id));
      if (live && lines && payments)
        setLoaded({ lines, payments, config, cashier: str(session?.cashier) });
    })();
    return () => {
      live = false;
    };
  }, [d.token, row.id, row.session_id, d.mutations]);
  return (
    <>
      <Button icon="printer" disabled={busy || !loaded} onClick={() => window.print()}>
        {t("Print receipt")}
      </Button>
      {loaded && (
        <PrintSheet>
          <article className="pos-receipt pos-receipt-paper">
            <ReceiptBody
              done={{
                order: row,
                lines: loaded.lines.map((l) => ({
                  product: str(l.product_id),
                  name: str(l.description) || d.refText("product", str(l.product_id)),
                  price: num(l.unit_price),
                  qty: num(l.quantity),
                  discountBp: num(l.discount_bp),
                })),
                tenders: loaded.payments.map((x) => ({
                  method: str(x.method) as Method,
                  amount: num(x.amount),
                })),
                change: 0,
                vat: vatByRate(loaded.lines),
              }}
              config={loaded.config}
              currency={str(row.currency) || undefined}
              cashier={loaded.cashier}
            />
          </article>
        </PrintSheet>
      )}
    </>
  );
}
