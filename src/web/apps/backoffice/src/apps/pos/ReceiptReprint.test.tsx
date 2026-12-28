// @vitest-environment jsdom
// A saved sale can be printed again (U011): the receipt holds the lines, the total and the payments
// read from the server, for a paid or refunded sale only.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { FieldMeta, ModelMeta, Row } from "../../api.ts";
import { DataProvider } from "../../data.tsx";
import { recordExtensionOf } from "../../extensions.ts";
import { formatDate, instantShort } from "../../format.ts";
import "../../registrations/pos.tsx";
import { ReceiptReprint } from "./ReceiptReprint.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const field = (name: string): FieldMeta => ({
  name,
  kind: "text",
  description: "",
  class: "none",
  personal_data: false,
  required: false,
});
const model = (name: string): ModelMeta => ({
  name,
  description: "",
  can_create: true,
  can_update: true,
  can_delete: false,
  fields: [field("name")],
  actions: [],
});
const models = [
  "pos_order",
  "pos_order_line",
  "pos_payment",
  "pos_session",
  "pos_config",
  "product",
  "hr_employee",
].map(model);

const rows: Record<string, Row[]> = {
  pos_order_line: [
    {
      id: "l1",
      order_id: "o1",
      product_id: "p1",
      quantity: 2,
      unit_price: 1495,
      discount_bp: 0,
      tax_rate_bp: 2500,
      tax: 598,
    },
  ],
  pos_payment: [{ id: "y1", order_id: "o1", method: "cash", amount: 2990 }],
  pos_session: [
    { id: "s1", config_id: "c1", cashier: "Ada" },
    { id: "s2", config_id: "c1", cashier: "ada.l" },
  ],
  hr_employee: [{ id: "e1", user: "ada.l", name: "Ada Lovelace" }],
  pos_config: [{ id: "c1", receipt_header: "Main street shop" }],
  product: [{ id: "p1", name: "Brass bell" }],
};

let container: HTMLDivElement;
let root: Root;

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      const [, name, verb] = /\/api\/(\w+)\/(\w+)/.exec(String(url))!;
      const body = JSON.parse(String(init?.body ?? "{}")) as { id?: string };
      const table = rows[name!] ?? [];
      const value =
        verb === "get" ? table.find((r) => r.id === body.id) : { rows: table, total: table.length };
      return new Response(JSON.stringify({ value }));
    }),
  );
  vi.stubGlobal("print", vi.fn());
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  document.body.replaceChildren();
  vi.unstubAllGlobals();
});

const until = async (done: () => boolean) => {
  for (let i = 0; i < 300 && !done(); i++)
    await act(async () => {
      await new Promise((next) => setTimeout(next, 20));
    });
};

async function open(state: string, more: Partial<Row> = {}) {
  const sale: Row = {
    id: "o1",
    session_id: "s1",
    currency: "EUR",
    receipt_number: "R-2026-000042",
    ordered_on: "2026-12-01",
    total: 2990,
    state,
    ...more,
  };
  await act(async () => {
    root.render(
      <DataProvider
        token="t"
        modules={[{ id: "pos", name: "POS", models }]}
        apps={[]}
        notify={() => {}}
        confirm={async () => true}
        linkFor={() => null}
      >
        <ReceiptReprint model={models[0]!} fields={models[0]!.fields} row={sale} busy={false} />
      </DataProvider>,
    );
  });
}

const button = () =>
  [...container.querySelectorAll("button")].find((b) => b.textContent === "Print receipt");
const paper = () => document.body.querySelector(".print-sheet")?.textContent ?? "";

describe("printing a saved sale again", () => {
  it("prints the receipt of a paid sale from its lines and payments", async () => {
    await open("paid");
    await until(() => paper().includes("Brass bell"));
    for (const part of ["Main street shop", "R-2026-000042", "2 × Brass bell", "29.90", "Cash"])
      expect(paper()).toContain(part);
    // The cash handed over is not stored: no change is printed.
    expect(paper()).not.toContain("Change");
    await act(async () => button()!.click());
    expect(window.print).toHaveBeenCalledTimes(1);
  }, 60_000);

  it("prints when it was paid, the session's cashier and the VAT in it (U008)", async () => {
    const at = "2026-12-01T13:45:00Z";
    await open("paid", { paid_at: at });
    await until(() => paper().includes("Brass bell"));
    for (const part of [instantShort(at)!.text, "Cashier: Ada", "VAT 25 % included", "5.98"])
      expect(paper()).toContain(part);
    expect(paper()).not.toContain(formatDate("2026-12-01") + "Cashier");
  });

  it("prints the name of a cashier who has an employee record, not the login", async () => {
    await open("paid", { session_id: "s2" });
    await until(() => paper().includes("Cashier: Ada Lovelace"));
    expect(paper()).toContain("Cashier: Ada Lovelace");
    expect(paper()).not.toContain("ada.l");
  });

  it("prints the day of a sale paid before the time was recorded", async () => {
    await open("refunded");
    await until(() => paper().includes("Brass bell"));
    expect(paper()).toContain(`R-2026-000042${formatDate("2026-12-01")}`);
  });

  it("offers nothing for a sale that was never paid", async () => {
    await open("draft");
    expect(button()).toBeUndefined();
    expect(paper()).toBe("");
  });

  it("is offered on a sale's record", () => {
    expect(recordExtensionOf("pos_order").actions).toHaveLength(1);
  });
});
