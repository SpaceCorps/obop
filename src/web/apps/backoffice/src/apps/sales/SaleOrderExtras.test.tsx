// @vitest-environment jsdom
// What a sales order says about itself: a printed quotation and confirmation carry the order's own
// dates, never the day of printing, and a partly invoiced order says how much is left. Lines that
// are being read or could not be read are named as such on paper.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";
import type { Row } from "../../api.ts";

const rows: Record<string, Row[]> = {};
/** What a read of the order's lines answers. */
let readLines: () => unknown = () => ({ rows: [], total: 0 });
vi.mock("../../api.ts", async (original) => ({
  ...(await original<object>()),
  call: async (_token: string, command: string) => ({
    kind: "ok",
    value: { rows: rows[command.split(".")[0]!] ?? [] },
    denied: [],
  }),
  search: async () => readLines(),
}));
const data = {
  token: "t",
  mutations: 0,
  models: new Map([
    ["invoice", {}],
    ["sale_order_line", {}],
  ]),
  refText: () => "Acme AB",
  linkTo: (_m: string, o: { id: string }) => `#/invoicing/invoice/${o.id}`,
};
vi.mock("../../data.tsx", async (original) => ({
  ...(await original<object>()),
  useData: () => data,
}));
const { OrderInvoice, QuoteDocument } = await import("./SaleOrderExtras.tsx");
const { recordExtensionOf } = await import("../../extensions.ts");
await import("../../registrations/sales.tsx");

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

/** The text on the page and in the print sheet under <body> after the reads have answered. */
async function shown(component: unknown, row: Row): Promise<string> {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  await act(async () => root.render(createElement(component as never, { row } as never)));
  await act(async () => {});
  const text = document.body.textContent ?? "";
  await act(async () => root.unmount());
  host.remove();
  return text;
}

const order = {
  id: "o1",
  number: "SO-00001",
  party_id: "p1",
  currency: "EUR",
  total_minor: 100_000,
  quote_date: "2026-10-01",
  confirmed_on: "2026-11-02",
};

it("prints the date kept on the order", async () => {
  expect(await shown(QuoteDocument, { ...order, state: "draft" })).toContain("DateOct 1, 2026");
  expect(await shown(QuoteDocument, { ...order, state: "confirmed" })).toContain("DateNov 2, 2026");
  // An order made before the date was kept prints none.
  const old = { ...order, state: "draft", quote_date: null, confirmed_on: null };
  expect(await shown(QuoteDocument, old)).not.toContain("Date");
});

it("says how much of a partly invoiced order is left", async () => {
  const invoice = (id: string, total: number, extra: Partial<Row> = {}) => ({
    id,
    number: `INV-${id}`,
    state: "posted",
    currency: "EUR",
    total_minor: total,
    ...extra,
  });
  rows.invoice = [invoice("1", 40_000)];
  let text = await shown(OrderInvoice, { ...order, state: "confirmed" });
  expect(text).toContain("Partly invoiced");
  expect(text).toContain("€400.00 of €1,000.00 is invoiced, €600.00 is left.");
  expect(text).toContain("Invoice INV-1");
  expect(text).not.toContain("InvoicedInvoice");
  // All of it, or nothing that stands: the invoices as before.
  rows.invoice = [invoice("1", 40_000), invoice("2", 60_000)];
  text = await shown(OrderInvoice, { ...order, state: "confirmed" });
  expect(text).not.toContain("Partly invoiced");
  expect(text).toContain("InvoicedInvoice INV-2");
  rows.invoice = [invoice("1", 40_000), invoice("3", -40_000, { credit_of: "1" })];
  text = await shown(OrderInvoice, { ...order, state: "confirmed" });
  expect(text).not.toContain("Partly invoiced");
  expect(text).toContain("CreditedCredit note INV-3");
});

it("calls a quotation cancelled before it was confirmed a quotation (D12)", async () => {
  const noun = recordExtensionOf("sale_order").noun!;
  const offer = { ...order, state: "cancelled", confirmed_on: null };
  const sold = { ...order, state: "cancelled" };
  expect([noun(offer), noun(sold), noun({ ...order, state: "confirmed" }), noun(null)]).toEqual([
    "Quotation",
    "Sales order",
    "Sales order",
    "Quotation",
  ]);
  expect(await shown(QuoteDocument, offer)).toContain("Cancelled quotation");
  expect(await shown(QuoteDocument, sold)).toContain("Cancelled order");
});

it("says on paper when the lines are being read or could not be read", async () => {
  const quote = { ...order, state: "draft" };
  const table = { id: "l1", description: "Oak table", quantity: 1, amount_minor: 100_000 };
  readLines = () => ({ rows: [table], total: 1 });
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  const paper = async () => {
    await act(async () =>
      root.render(createElement(QuoteDocument as never, { row: quote } as never)),
    );
    await act(async () => {});
    return document.querySelector("body > .print-sheet")!.textContent!;
  };
  expect(await paper()).toMatch(/AmountOak table.*Total/);
  data.mutations++;
  readLines = () => new Promise(() => {});
  expect(await paper()).toMatch(/AmountLoading…Total€1,000.00/);
  data.mutations++;
  readLines = () => ({ error: "The database is resting", status: 500 });
  expect(await paper()).toMatch(/AmountCould not load recordsTotal€1,000.00/);
  await act(async () => root.unmount());
  host.remove();
});
