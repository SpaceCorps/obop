// Purchase: Print on an order, and the printable document for the vendor, like the sales quotation
// (apps/sales/SaleOrderExtras.tsx). Until the order is confirmed it is a request for quotation.
// Nothing is sent from here: the person prints it or saves it as PDF in the print dialog (U127).
// It only reads, the same records REST, MCP and the CLI read.
import { useEffect, useState } from "react";
import { Button, InstanceLogo, fmt, t } from "@obop/ui";
import { search, type Row } from "../../api.ts";
import { useData } from "../../data.tsx";
import { formatDate, money, rowCurrency } from "../../format.ts";
import type { RecordExtProps } from "../../extensions.ts";
import { useOrderLines } from "../sales/orderLines.ts";
import { PrintSheet } from "../sales/PrintSheet.tsx";
import "../sales/sales.css";
import "./order-print.css";

const str = (v: unknown) => (typeof v === "string" ? v : "");
const num = (v: unknown) => (typeof v === "number" && Number.isFinite(v) ? v : 0);
/** A date as written, or nothing (formatDate writes a dash for none). */
const day = (v: unknown) => (str(v) ? formatDate(v) : "");

/** The rows of `model` whose `field` is `value`, reloaded after every write of the session. */
function useRows(model: string, field: string, value: unknown): Row[] {
  const d = useData();
  const wanted = d.models.has(model) ? str(value) : "";
  const [got, setGot] = useState<{ of: string; rows: Row[] }>({ of: "", rows: [] });
  useEffect(() => {
    if (!wanted) return;
    let live = true;
    void search(d.token, model, {
      filter: [{ field, op: "eq", value: wanted }],
      limit: 500,
    }).then((r) => {
      if (live && !("error" in r)) setGot({ of: wanted, rows: r.rows });
    });
    return () => {
      live = false;
    };
  }, [d.token, model, field, wanted, d.mutations]);
  return got.of === wanted ? got.rows : [];
}

export function PrintOrder({ busy }: RecordExtProps) {
  return (
    <Button icon="printer" disabled={busy} onClick={() => window.print()}>
      {t("Print")}
    </Button>
  );
}

/** One fact of the sheet's head, left out when there is nothing to say. */
function Fact({ label, children }: { label: string; children: string }) {
  if (!children) return null;
  return (
    <div>
      <dt>{label}</dt>
      <dd>{children}</dd>
    </div>
  );
}

/** The order as it prints (PrintSheet: on paper only), and on screen, before it is confirmed,
 * a line that says it goes to the vendor by hand. */
export function OrderDocument({ row }: RecordExtProps) {
  const d = useData();
  const { lines, missing } = useOrderLines("purchase_order_line", row.id);
  const vendor = useRows("purchase_vendor", "id", row.vendor_id)[0];
  const party = useRows("party", "id", vendor?.party_id)[0];
  const location = useRows("inventory_location", "id", row.receive_location_id)[0];
  const warehouse = useRows("inventory_warehouse", "id", location?.warehouse_id)[0];
  const cur = rowCurrency(row);
  const unsent = row.state === "draft" || row.state === "sent";
  const title =
    row.state === "cancelled"
      ? t("Cancelled order")
      : unsent
        ? t("Request for quotation")
        : t("Purchase order");
  const taxId = str(party?.tax_id);
  return (
    <>
      {unsent && (
        <p className="hint rec-note">
          {t(
            "Orders are not sent from here. Print the order or save it as PDF and send it to the vendor yourself.",
          )}
        </p>
      )}
      <PrintSheet>
        <article className="so-print po-print">
          <header>
            <InstanceLogo variant="full" size={32} />
            <div>
              <h1>{title}</h1>
              <p className="so-print-no">{str(row.number)}</p>
            </div>
          </header>
          <dl className="so-print-meta">
            {party && (
              <div>
                <dt>{t("Vendor")}</dt>
                <dd>{str(party.name)}</dd>
                {!!str(party.email) && <dd>{str(party.email)}</dd>}
                {!!taxId && <dd>{t("VAT ID {id}", { id: taxId })}</dd>}
              </div>
            )}
            <Fact label={t("Order date")}>{day(row.ordered_on)}</Fact>
            <Fact label={t("Expected arrival")}>{day(row.expected_on)}</Fact>
            {location && (
              <div>
                <dt>{t("Deliver to")}</dt>
                <dd>{str(location.name)}</dd>
                {warehouse && <dd>{str(warehouse.name)}</dd>}
                {!!str(warehouse?.address) && (
                  <dd className="po-print-address">{str(warehouse?.address)}</dd>
                )}
              </div>
            )}
            <Fact label={t("Our customer number")}>{str(vendor?.vendor_reference)}</Fact>
            <Fact label={t("Your reference")}>{str(row.reference)}</Fact>
          </dl>
          <table>
            <thead>
              <tr>
                <th>{t("Product")}</th>
                <th className="num">{t("Quantity")}</th>
                <th className="num">{t("Unit price")}</th>
                <th className="num">{t("Amount")}</th>
              </tr>
            </thead>
            <tbody>
              {missing && (
                <tr>
                  <td colSpan={4}>{missing}</td>
                </tr>
              )}
              {lines.map((l) => {
                const product = str(l.product_id) ? d.refText("product", str(l.product_id)) : "";
                const wording = str(l.description);
                return (
                  <tr key={l.id}>
                    <td>
                      {product || wording}
                      {!!product && !!wording && wording !== product && (
                        <div className="po-print-wording">{wording}</div>
                      )}
                    </td>
                    <td className="num">{fmt.integer(num(l.quantity))}</td>
                    <td className="num">{money(num(l.unit_price), cur)}</td>
                    <td className="num">{money(num(l.amount), cur)}</td>
                  </tr>
                );
              })}
            </tbody>
            <tfoot>
              <tr>
                <th colSpan={3}>{t("Total")}</th>
                <td className="num">{money(num(row.total), cur)}</td>
              </tr>
            </tfoot>
          </table>
          {!!str(row.notes) && <p className="po-print-notes">{str(row.notes)}</p>}
        </article>
      </PrintSheet>
    </>
  );
}
