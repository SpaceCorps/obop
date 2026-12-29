// Sales: Print on a quotation or order, the printable quotation, and on a confirmed order the
// invoice that confirming made (UI plan 3.3).
import { t } from "@obop/ui";
import { registerRecordExtension } from "../extensions.ts";
import { OrderInvoice, PrintQuote, QuoteDocument } from "../apps/sales/SaleOrderExtras.tsx";

registerRecordExtension("sale_order", {
  actions: [PrintQuote],
  panels: [OrderInvoice, QuoteDocument],
  // The model's name, "Quotation / Order", is a menu entry and not a word for one record. A
  // quotation that was cancelled before it was confirmed stays a quotation (D12).
  noun: (row) =>
    row?.state === "confirmed" || (row?.state === "cancelled" && row.confirmed_on)
      ? t("Sales order")
      : t("Quotation"),
});
