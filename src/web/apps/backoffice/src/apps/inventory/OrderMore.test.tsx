// @vitest-environment jsdom
// "Order more" on a low stock item (U146): a draft purchase order to the vendor the product was last
// ordered from, up to the reorder level, or a line on that vendor's open draft.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage, type ToastAction } from "@obop/ui";
import type { ModuleMeta, Row } from "../../api.ts";
import { DataProvider } from "../../data.tsx";
import { recordExtensions } from "../../extensions.ts";
import "../../registrations/inventory.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const field = (name: string, kind = "text", to?: string) => ({
  name,
  kind,
  class: "none",
  description: "",
  ...(to ? { to } : {}),
});
const model = (name: string, fields: object[] = []) => ({
  name,
  description: "",
  fields,
  actions: [],
  can_create: true,
});
const inventory = {
  id: "inventory",
  name: "Inventory",
  models: [model("inventory_item", [field("quantity", "number")])],
} as unknown as ModuleMeta;
const purchase = {
  id: "purchase",
  name: "Purchase",
  models: [
    model("purchase_order", [
      field("vendor_id", "ref", "purchase_vendor"),
      field("receive_location_id", "ref", "inventory_location"),
    ]),
    model("purchase_order_line", [field("quantity", "number")]),
  ],
} as unknown as ModuleMeta;

const item = {
  id: "i1",
  product_id: "p1",
  location_id: "loc1",
  quantity: 2,
  reorder_level: 10,
  below_reorder: true,
};

let container: HTMLDivElement;
let root: Root;
let sent: [string, Record<string, unknown>][];
let drafts: Row[];
let refuseLine: string;
let bought: boolean;
const notify = vi.fn<(text: string, tone?: string, opts?: { action?: ToastAction }) => void>();

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  sent = [];
  drafts = [];
  refuseLine = "";
  bought = true;
  notify.mockReset();
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: { body?: string }) => {
      const body = JSON.parse(init?.body ?? "{}");
      const ok = (value: unknown) => Response.json({ value, denied: [] });
      const rows = (all: object[]) => ok({ rows: all, total: all.length });
      const path = url.split("/api/")[1]!.split("?")[0]!;
      const where = JSON.stringify(body.filter ?? []);
      if (path === "purchase_order_line/search")
        return rows(
          bought ? [{ id: "l0", order_id: "o0", product_id: "p1", unit_price: 750 }] : [],
        );
      if (path === "purchase_vendor/search") return rows([{ id: "v2", name: "Acme" }]);
      if (path === "purchase_order/search") {
        if (where.includes("draft")) return rows(drafts);
        // A newer order of the product, to another vendor, was cancelled.
        if (!where.includes("cancelled")) return rows([{ id: "o9", vendor_id: "v9" }]);
        return rows([{ id: "o0", vendor_id: "v1", ordered_on: "2026-01-05" }]);
      }
      if (path.endsWith("/search") || path.endsWith("/list")) return rows([]);
      sent.push([path, body]);
      if (path === "purchase_order/create") return ok({ id: "o1", number: "PO-00009" });
      if (path === "purchase_order_line/create" && refuseLine)
        return Response.json({ error: refuseLine }, { status: 400 });
      return ok({});
    }),
  );
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  document.body.innerHTML = "";
  vi.unstubAllGlobals();
});

const settle = async () => act(async () => new Promise((r) => setTimeout(r, 0)));
const button = (name: string) =>
  [...document.body.querySelectorAll("button")].find((b) => b.textContent?.trim() === name);

async function show(row: Row, modules: ModuleMeta[] = [inventory, purchase]) {
  const actions = recordExtensions.inventory_item!.actions!;
  await act(async () =>
    root.render(
      <DataProvider
        token="t"
        modules={modules}
        apps={[]}
        notify={notify}
        confirm={async () => true}
        linkFor={(m, o) => `#/purchase/${m}/${o?.id ?? ""}`}
      >
        {actions.map((Action, i) => (
          <Action key={i} model={inventory.models[0]!} fields={[]} row={row} busy={false} />
        ))}
      </DataProvider>,
    ),
  );
}

async function orderMore() {
  await act(async () => button("Order more")!.click());
  for (let i = 0; i < 4; i++) await settle();
}

describe("order more of a low item", () => {
  it("is offered for a low item only, and only with Purchase", async () => {
    await show({ ...item, below_reorder: false });
    expect(button("Order more")).toBeUndefined();
    await show(item, [inventory]);
    expect(button("Order more")).toBeUndefined();
    await show(item);
    expect(button("Order more")).toBeDefined();
  });

  it("drafts an order to the last vendor up to the reorder level", async () => {
    await show(item);
    await orderMore();
    expect(document.body.querySelector<HTMLInputElement>("#om-qty")!.value).toBe("8");
    await act(async () => button("Create draft order")!.click());
    for (let i = 0; i < 4; i++) await settle();
    expect(sent).toEqual([
      ["purchase_order/create", { vendor_id: "v1", receive_location_id: "loc1" }],
      [
        "purchase_order_line/create",
        { order_id: "o1", product_id: "p1", quantity: 8, unit_price: 750 },
      ],
    ]);
    expect(notify).toHaveBeenLastCalledWith(expect.stringContaining("PO-00009"), "ok", {
      action: { label: "Open PO-00009", href: "#/purchase/purchase_order/o1" },
    });
  });

  it("keeps the one order a line was refused on, and links to it", async () => {
    refuseLine = "unit_price is required";
    await show(item);
    await orderMore();
    const press = async (name: string) => {
      await act(async () => button(name)!.click());
      for (let i = 0; i < 4; i++) await settle();
    };
    await press("Create draft order");
    expect(document.body.querySelector('[role="alert"]')!.textContent).not.toBe("");
    const link = [...document.body.querySelectorAll("a")].find(
      (a) => a.textContent === "Open PO-00009",
    );
    expect(link?.getAttribute("href")).toBe("#/purchase/purchase_order/o1");
    await press("Add to draft order");
    expect(sent.map(([path]) => path)).toEqual([
      "purchase_order/create",
      "purchase_order_line/create",
      "purchase_order_line/create",
    ]);
  });

  it("adds the line to the vendor's open draft", async () => {
    drafts = [{ id: "o7", number: "PO-00007", vendor_id: "v1", receive_location_id: "loc1" }];
    await show(item);
    await orderMore();
    expect(document.body.textContent).toContain("PO-00007");
    await act(async () => button("Add to draft order")!.click());
    for (let i = 0; i < 4; i++) await settle();
    expect(sent).toEqual([
      [
        "purchase_order_line/create",
        { order_id: "o7", product_id: "p1", quantity: 8, unit_price: 750 },
      ],
    ]);
  });
});

describe("the message of a refused order", () => {
  const vendors = {
    ...purchase,
    models: [...purchase.models, model("purchase_vendor", [field("name")])],
  } as unknown as ModuleMeta;
  const message = () => document.body.querySelector("[role=alert]")?.textContent ?? null;
  const create = async () => {
    await act(async () => button("Create draft order")!.click());
    for (let i = 0; i < 4; i++) await settle();
  };
  const quantity = async (value: string) => {
    const box = document.body.querySelector<HTMLInputElement>("#om-qty")!;
    const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    await act(async () => {
      set.call(box, value);
      box.dispatchEvent(new Event("input", { bubbles: true }));
    });
  };
  const chooseVendor = async () => {
    await act(async () => document.getElementById("om-vendor")!.click());
    await settle();
    const acme = [...document.body.querySelectorAll("[role=option]")].find((o) =>
      o.textContent?.includes("Acme"),
    )!;
    await act(async () => {
      acme.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, cancelable: true }));
    });
    await settle();
  };

  it("goes once a vendor is chosen, and not when the quantity changes", async () => {
    bought = false;
    await show(item, [inventory, vendors]);
    await orderMore();
    await create();
    expect(message()).toBe("Choose a vendor");
    await quantity("9");
    expect(message()).toBe("Choose a vendor");
    await chooseVendor();
    expect(message()).toBeNull();
  });

  it("goes once the quantity changes, and not when a vendor is chosen", async () => {
    await show(item, [inventory, vendors]);
    await orderMore();
    await quantity("0");
    await create();
    expect(message()).toBe("Enter a quantity above zero");
    await chooseVendor();
    expect(message()).toBe("Enter a quantity above zero");
    await quantity("9");
    expect(message()).toBeNull();
  });

  it("stays when the server refused, until the order is tried again", async () => {
    refuseLine = "The period is closed";
    await show(item, [inventory, vendors]);
    await orderMore();
    await create();
    expect(message()).toContain("The period is closed");
    await quantity("0");
    await chooseVendor();
    expect(message()).toContain("The period is closed");
    // The next try replaces it, and what that try says goes with its field again.
    await create();
    expect(message()).toBe("Enter a quantity above zero");
    await quantity("9");
    expect(message()).toBeNull();
  });
});
