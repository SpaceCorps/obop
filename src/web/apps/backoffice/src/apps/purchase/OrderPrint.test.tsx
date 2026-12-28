// @vitest-environment jsdom
// What goes to the vendor on paper (U127): a request for quotation until the order is confirmed,
// then a purchase order, with the vendor, where the goods go, our customer number and the lines.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";
import type { Row } from "../../api.ts";

const rows: Record<string, Row[]> = {
  purchase_order_line: [
    {
      id: "l1",
      order_id: "o1",
      product_id: "pr1",
      description: "Oak board",
      quantity: 4,
      unit_price: 1250,
      amount: 5000,
    },
  ],
  purchase_vendor: [{ id: "v1", party_id: "p1", vendor_reference: "C-4471" }],
  party: [{ id: "p1", name: "Example Sawmill AB", email: "sales@example.test" }],
  inventory_location: [{ id: "loc1", name: "Dock 1", warehouse_id: "wh1" }],
  inventory_warehouse: [
    { id: "wh1", name: "North warehouse", address: "Testgatan 1\n111 22 Town" },
  ],
};
vi.mock("../../api.ts", async (original) => ({
  ...(await original<object>()),
  search: async (_token: string, model: string) => ({
    rows: rows[model] ?? [],
    total: rows[model]?.length ?? 0,
  }),
}));
const data = {
  token: "t",
  mutations: 0,
  models: new Map(Object.keys(rows).map((m) => [m, {}])),
  refText: () => "Oak board",
};
vi.mock("../../data.tsx", async (original) => ({
  ...(await original<object>()),
  useData: () => data,
}));
const { OrderDocument, PrintOrder } = await import("./OrderPrint.tsx");

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const order = {
  id: "o1",
  number: "PO-00001",
  vendor_id: "v1",
  currency: "EUR",
  ordered_on: "2026-10-01",
  expected_on: "2026-10-09",
  receive_location_id: "loc1",
  notes: "Ring at the back door.",
  total: 5000,
};

/** The print sheet and the panel's own text, after the reads have answered. */
async function shown(row: Row): Promise<{ paper: string; screen: string }> {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  await act(async () => root.render(createElement(OrderDocument as never, { row } as never)));
  for (let i = 0; i < 4; i++) await act(async () => {});
  const paper = document.querySelector("body > .print-sheet")?.textContent ?? "";
  const screen = host.textContent ?? "";
  await act(async () => root.unmount());
  host.remove();
  return { paper, screen };
}

it("asks for a quotation before the order is confirmed, and orders after it", async () => {
  const draft = await shown({ ...order, state: "draft" });
  expect(draft.paper).toContain("Request for quotation");
  expect(draft.screen).toContain("Orders are not sent from here.");
  const confirmed = await shown({ ...order, state: "confirmed" });
  expect(confirmed.paper).toContain("Purchase order");
  expect(confirmed.paper).not.toContain("Request for quotation");
  expect(confirmed.screen).toBe("");
});

it("prints the vendor, the destination, our customer number and the lines", async () => {
  const { paper } = await shown({ ...order, state: "sent" });
  for (const part of [
    "PO-00001",
    "Example Sawmill AB",
    "sales@example.test",
    "Oct 1, 2026",
    "Oct 9, 2026",
    "Dock 1",
    "North warehouse",
    "Testgatan 1",
    "Our customer numberC-4471",
    "Oak board",
    "€12.50",
    "€50.00",
    "Ring at the back door.",
  ])
    expect(paper).toContain(part);
  // The product is named once, although the line took its description from it.
  expect(paper.match(/Oak board/g)).toHaveLength(1);
});

it("prints with the browser's dialog", async () => {
  const print = vi.fn();
  vi.stubGlobal("print", print);
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  await act(async () => root.render(createElement(PrintOrder as never, { busy: false } as never)));
  act(() => host.querySelector("button")!.click());
  expect(print).toHaveBeenCalledOnce();
  await act(async () => root.unmount());
  host.remove();
  vi.unstubAllGlobals();
});
