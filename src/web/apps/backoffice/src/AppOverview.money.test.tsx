// @vitest-environment jsdom
// An app's overview sums the amount the board and the cards sum (the package's `card_sum`), not the
// first money field: a shop's pending orders are what the customers will pay, after discounts.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setInstanceDefaults, setLanguage } from "@obop/ui";
import type { FieldMeta, ModelMeta, ModuleMeta } from "./api.ts";
import { AppOverview } from "./AppOverview.tsx";
import type { App } from "./Chrome.tsx";
import { DataProvider } from "./data.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const field = (name: string, extra: Partial<FieldMeta> = {}): FieldMeta => ({
  name,
  kind: "text",
  description: "",
  class: "none",
  personal_data: false,
  required: false,
  ...extra,
});
const order: ModelMeta = {
  name: "ecommerce_order",
  description: "",
  can_create: false,
  can_update: true,
  can_delete: false,
  fields: [
    field("number"),
    field("state", { kind: "select", options: ["pending", "paid"] }),
    field("subtotal", { kind: "money" }),
    field("total", { kind: "money" }),
  ],
  actions: [
    {
      id: "ecommerce_order.pay",
      description: "Pay",
      needs_approval: false,
      field: "state",
      from: "pending",
      to: "paid",
    },
  ],
  ui: { card_sum: "total" },
};
const module_: ModuleMeta = { id: "ecommerce", name: "eCommerce", models: [order] };
const app: App = { id: "ecommerce", name: "eCommerce", color: "#000", module: module_ };
const sums: Record<string, number> = { subtotal: 280770, total: 278673 };

let container: HTMLDivElement;
let root: Root;

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  await setInstanceDefaults({ currency: "EUR" });
  vi.stubGlobal(
    "fetch",
    vi.fn(async (_url: string, init?: RequestInit) => {
      const body = JSON.parse(String(init?.body ?? "{}"));
      const measures: { op: string; field?: string }[] = body.aggregate?.measures ?? [];
      const sum = measures.find((m) => m.op === "sum")?.field;
      const groups = sum
        ? [{ key: { state: "pending" }, count: 3, measures: { [`sum:${sum}`]: sums[sum] } }]
        : [];
      return new Response(JSON.stringify({ value: { groups, rows: [], total: 0 } }));
    }),
  );
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
});

describe("an app's overview", () => {
  it("sums the amount the package names for its cards", async () => {
    await act(async () => {
      root.render(
        <DataProvider
          token="t"
          modules={[module_]}
          apps={[app]}
          notify={() => {}}
          confirm={async () => true}
          linkFor={() => null}
        >
          <AppOverview app={app} route={{ app: "ecommerce" } as never} go={() => {}} />
        </DataProvider>,
      );
    });
    await act(async () => {});
    expect(container.textContent).toContain("€2,786.73");
    expect(container.textContent).not.toContain("€2,807.70");
  });
});

describe("the New button of an app's overview (U098)", () => {
  const buttons = async (name: string) => {
    const made: ModelMeta = { ...order, name, can_create: true };
    const hr: ModuleMeta = { id: "hr", name: "HR", models: [made] };
    const hrApp: App = { id: "hr", name: "HR", color: "#000", module: hr };
    await act(async () => {
      root.render(
        <DataProvider
          token="t"
          modules={[hr]}
          apps={[hrApp]}
          notify={() => {}}
          confirm={async () => true}
          linkFor={() => null}
        >
          <AppOverview app={hrApp} route={{ app: "hr" } as never} go={() => {}} />
        </DataProvider>,
      );
    });
    return [...container.querySelectorAll("button")].map((b) => b.textContent?.trim());
  };

  it("writes the record's name as part of the sentence", async () => {
    expect(await buttons("hr_leave_request")).toContain("New leave request");
  });

  it("calls a sales document by what it is, not by its menu name (U201)", async () => {
    expect(await buttons("sale_order")).toContain("New quotation");
  });
});
