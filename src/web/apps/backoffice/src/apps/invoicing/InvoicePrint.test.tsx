// @vitest-environment jsdom
// The printed invoice is the invoice as issued: the customer kept at posting, the dates and the
// references, every line, and a credit note named as one with the invoice it takes back.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, expect, it, vi } from "vite-plus/test";
import type { Row } from "../../api.ts";

const rows: Record<string, Row[]> = {};
const posting: { credit_of?: string } = {};
vi.mock("../../api.ts", async (original) => ({
  ...(await original<object>()),
  // Pages of two, as the server pages a long list of lines.
  search: async (
    _token: string,
    model: string,
    q: { filter: { field: string; value: unknown }[]; offset?: number },
  ) => {
    const found = (rows[model] ?? []).filter((r) =>
      (q.filter ?? []).every((f) => r[f.field] === f.value),
    );
    const from = q.offset ?? 0;
    const page = model === "invoice_line" ? found.slice(from, from + 2) : found;
    return { rows: page, total: found.length, denied: [] };
  },
  call: async () => ({ kind: "ok", value: posting, denied: [] }),
}));
const field = (name: string) => ({ name });
const fields = ["state", "issue_date", "due_date", "our_reference", "their_reference"].map(field);
const data = {
  token: "t",
  models: new Map([
    ["invoice", { model: { fields } }],
    ["accounting_se_company", { model: { fields: [] } }],
  ]),
  refText: () => "",
  recordLabel: () => "",
};
vi.mock("../../data.tsx", async (original) => ({
  ...(await original<object>()),
  useData: () => data,
}));
const { InvoicePrint } = await import("./InvoicePrint.tsx");

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const line = (id: string, invoice: string, price: number) => ({
  id,
  invoice_id: invoice,
  description: `Work ${id}`,
  quantity: 1,
  unit_price_minor: price,
  amount_minor: price,
});

beforeEach(() => {
  for (const k of Object.keys(rows)) delete rows[k];
  delete posting.credit_of;
  rows.party = [{ id: "p1", name: "Acme Holding AB", tax_id: "SE999", email: "new@acme.example" }];
});

async function printed(id: string): Promise<string> {
  const host = document.createElement("div");
  const root = createRoot(host);
  await act(async () =>
    root.render(createElement(InvoicePrint, { app: "invoicing", id, go: () => {} })),
  );
  await act(async () => {});
  const text = host.querySelector("article")?.textContent ?? "";
  await act(async () => root.unmount());
  return text;
}

it("prints a posted invoice as it was issued, with every line", async () => {
  rows.invoice = [
    {
      id: "i1",
      party_id: "p1",
      state: "posted",
      number: "INV-2026-00001",
      issue_date: "2026-12-01",
      due_date: "2026-12-31",
      our_reference: "Anna Berg",
      their_reference: "PO 4711",
      currency: "SEK",
      total_minor: 600,
      customer_name: "Acme AB",
      customer_tax_id: "SE111",
    },
  ];
  rows.invoice_line = [line("a", "i1", 100), line("b", "i1", 200), line("c", "i1", 300)];
  const text = await printed("i1");
  expect(text).toContain("Acme AB");
  expect(text).toContain("SE111");
  expect(text).not.toContain("Acme Holding");
  expect(text).not.toContain("SE999");
  expect(text).toContain("Issue dateDec 1, 2026");
  expect(text).toContain("Due dateDec 31, 2026");
  expect(text).toContain("Our referenceAnna Berg");
  expect(text).toContain("Their referencePO 4711");
  for (const id of ["a", "b", "c"]) expect(text).toContain(`Work ${id}`);
});

it("prints a draft, and an invoice posted before the customer was kept, with the contact", async () => {
  rows.invoice = [
    { id: "i1", party_id: "p1", state: "draft", total_minor: 0 },
    { id: "i2", party_id: "p1", state: "posted", number: "INV-2025-00007", total_minor: 0 },
  ];
  for (const id of ["i1", "i2"]) {
    const text = await printed(id);
    expect(text).toContain("Acme Holding AB");
    expect(text).toContain("SE999");
  }
});

it("names a credit note and the invoice it credits", async () => {
  const original = { id: "i1", state: "posted", number: "INV-2026-00001", total_minor: 100 };
  const credit = { id: "c1", state: "posted", number: "INV-2026-00002", total_minor: -100 };
  rows.invoice = [original, { ...credit, credit_of: "i1" }];
  let text = await printed("c1");
  expect(text).toContain("Credit note");
  expect(text).toContain("Credits invoiceINV-2026-00001");
  // A credit note made before it named its invoice: the entry of the credit does.
  rows.invoice = [original, credit];
  posting.credit_of = "i1";
  text = await printed("c1");
  expect(text).toContain("Credit note");
  expect(text).toContain("Credits invoiceINV-2026-00001");
});

it("prints the invoice of a Swedish company in Swedish, seller first and VAT on top", async () => {
  rows.invoice = [
    {
      id: "v1",
      party_id: "p1",
      state: "draft",
      currency: "SEK",
      total_minor: 700000,
      vat_percent: "25",
      issue_date: "2026-12-31",
      due_date: "2027-01-14",
      our_reference: "Anna Berg",
      customer_address: "Gatan 1\n111 11 Stockholm",
      payment_info: "IBAN SE00 1234",
    },
  ];
  rows.invoice_line = [{ ...line("a", "v1", 700000), unit: "st" }];
  rows.accounting_se_company = [
    { id: "c1", name: "Seller AB", org_number: "556000-0000", vat_number: "SE1", f_skatt: true },
  ];
  const text = (await printed("v1")).replace(/\s/g, " ");
  const order = [
    "Seller AB",
    "FAKTURA",
    "Kundadress",
    "Acme Holding AB",
    "Gatan 1",
    "Fakturadatum:26-12-31",
    "Förfallodag:27-01-14",
    "14 dagar netto",
    "Vår referens:Anna Berg",
    "Beskrivning",
    "Summa:7 000,00",
    "Mervärdeskatt 25%1 750,00",
    "Total SUMMA:8 750,00 SEK",
    "Iban:SE00 1234",
    "Org.nr 556000-0000",
    "Godkänd för F-skatt",
  ];
  const at = order.map((part) => text.indexOf(part));
  expect(at.filter((i) => i < 0)).toEqual([]);
  expect(at).toEqual([...at].sort((a, b) => a - b));
});
