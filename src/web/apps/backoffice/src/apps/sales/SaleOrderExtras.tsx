// Sales additions to a quotation or order (UI plan 3.3): a Print button with a printable quotation,
// and the order's invoices and credit notes, each with a link to it. Both only read
// (`sale_order_line.search`, `invoice.search`); the CLI, REST and MCP read the same records.
import { Fragment, useEffect, useState } from "react";
import { Button, Notice, t } from "@obop/ui";
import { call, type Row } from "../../api.ts";
import { useData } from "../../data.tsx";
import { formatDate, money, rowCurrency } from "../../format.ts";
import type { RecordExtProps } from "../../extensions.ts";
import { useOrderLines } from "./orderLines.ts";
import { PrintSheet } from "./PrintSheet.tsx";
import "./sales.css";

const num = (v: unknown) => (typeof v === "number" && Number.isFinite(v) ? v : 0);
const str = (v: unknown) => (typeof v === "string" ? v : "");

/** Rows of `model` whose `field` is `id`, reloaded after every write of the session. */
function useChildren(model: string, field: string, id: string, enabled = true): Row[] | null {
  const d = useData();
  const [rows, setRows] = useState<Row[] | null>(null);
  const can = enabled && d.models.has(model);
  useEffect(() => {
    if (!can) return;
    let live = true;
    void call(d.token, `${model}.search`, {
      filter: [{ field, op: "eq", value: id }],
      limit: 500,
    }).then((r) => {
      if (live) setRows(r.kind === "ok" ? (r.value as { rows: Row[] }).rows : []);
    });
    return () => {
      live = false;
    };
  }, [d.token, model, field, id, can, d.mutations]);
  return can ? rows : [];
}

export function PrintQuote({ busy }: RecordExtProps) {
  return (
    <Button icon="printer" disabled={busy} onClick={() => window.print()}>
      {t("Print")}
    </Button>
  );
}

/** The quotation as it prints: hidden on screen, the only thing on paper (PrintSheet). */
export function QuoteDocument({ row }: RecordExtProps) {
  const d = useData();
  const { lines, missing } = useOrderLines("sale_order_line", row.id);
  const cur = rowCurrency(row);
  const title =
    row.state === "confirmed"
      ? t("Order confirmation")
      : row.state === "cancelled"
        ? row.confirmed_on
          ? t("Cancelled order")
          : t("Cancelled quotation")
        : t("Quotation");
  const customer = str(row.party_id) ? d.refText("party", str(row.party_id)) : "";
  // The date of the document, kept on the order: the day of printing would move the end of an
  // offer with every print. An order made before the date was kept prints none.
  const dated = str(row.state === "confirmed" ? row.confirmed_on : row.quote_date);
  return (
    <PrintSheet>
      <article className="so-print">
        <header>
          <h1>{title}</h1>
          <p className="so-print-no">{str(row.number)}</p>
        </header>
        <dl className="so-print-meta">
          {customer && (
            <div>
              <dt>{t("Customer")}</dt>
              <dd>{customer}</dd>
            </div>
          )}
          {dated && (
            <div>
              <dt>{t("Date")}</dt>
              <dd>{formatDate(dated)}</dd>
            </div>
          )}
        </dl>
        <table>
          <thead>
            <tr>
              <th>{t("Description")}</th>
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
            {lines.map((l) => (
              <tr key={l.id}>
                <td>{str(l.description) || d.refText("product", str(l.product_id))}</td>
                <td className="num">{num(l.quantity)}</td>
                <td className="num">{money(num(l.unit_price_minor), cur)}</td>
                <td className="num">{money(num(l.amount_minor), cur)}</td>
              </tr>
            ))}
          </tbody>
          <tfoot>
            <tr>
              <th colSpan={3}>{t("Total")}</th>
              <td className="num">{money(num(row.total_minor), cur)}</td>
            </tr>
          </tfoot>
        </table>
      </article>
    </PrintSheet>
  );
}

/** What of an order is invoiced, when that is a part of its total: posted invoices and credit
 * notes, in the order's currency. `null` when nothing or all of it is, or it cannot be told. */
function partOf(order: Row, invoices: Row[]): { billed: number; total: number } | null {
  const total = order.total_minor;
  const posted = invoices.filter((i) => i.state === "posted");
  const told = posted.every(
    (i) => typeof i.total_minor === "number" && rowCurrency(i) === rowCurrency(order),
  );
  if (typeof total !== "number" || !told) return null;
  const billed = posted.reduce((sum, i) => sum + num(i.total_minor), 0);
  return billed > 0 && billed < total ? { billed, total } : null;
}

/** The order's invoices, credit notes included, each one tap away. */
export function OrderInvoice({ row }: RecordExtProps) {
  const d = useData();
  const invoices = useChildren("invoice", "sale_order_id", row.id);
  const live = invoices?.filter((i) => i.state !== "cancelled") ?? [];
  const part = partOf(row, live);
  // A partly invoiced order says so once for its posted invoices, instead of "Invoiced" on each.
  const shown = part ? live.filter((i) => i.state !== "posted") : live;
  if (!live.length) return null;
  const cur = rowCurrency(row);
  const name = (inv: Row) => {
    const number = str(inv.number) || "—";
    return str(inv.credit_of) !== ""
      ? t("Credit note {number}", { number })
      : t("Invoice {number}", { number });
  };
  return (
    <div className="so-invoice stack">
      {part && (
        <Notice tone="info" title={t("Partly invoiced")}>
          {t("{billed} of {total} is invoiced, {left} is left.", {
            billed: money(part.billed, cur),
            total: money(part.total, cur),
            left: money(part.total - part.billed, cur),
          })}
          {live
            .filter((i) => i.state === "posted")
            .map((inv, n) => {
              const to = d.linkTo("invoice", { id: inv.id });
              return (
                <Fragment key={inv.id}>
                  {n ? ", " : " "}
                  {to ? <a href={to}>{name(inv)}</a> : name(inv)}
                </Fragment>
              );
            })}
        </Notice>
      )}
      {shown.map((inv) => {
        const to = d.linkTo("invoice", { id: inv.id });
        const draft = inv.state === "draft";
        const credit = str(inv.credit_of) !== "";
        const title = draft
          ? credit
            ? t("A draft credit note is ready")
            : t("A draft invoice is ready")
          : credit
            ? t("Credited")
            : t("Invoiced");
        return (
          <Notice
            key={inv.id}
            tone="success"
            title={title}
            action={
              to ? (
                <Button size="sm" iconEnd="arrow-right" onClick={() => (location.hash = to)}>
                  {t("Open invoice")}
                </Button>
              ) : undefined
            }
          >
            {draft ? t("Accounting posts it to send it to the customer.") : name(inv)}
          </Notice>
        );
      })}
    </div>
  );
}
