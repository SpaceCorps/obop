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
/** The currency of the last order of the product. */
let lastCurrency: string;
/** Why the server does not say which drafts are open. */
let draftsFail: string;
/** The path whose answers are held back until `release`, the oldest first. */
let hold: string;
let held: (() => void)[];
const notify = vi.fn<(text: string, tone?: string, opts?: { action?: ToastAction }) => void>();

beforeEach(async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  provideCatalogue("en", {});
  await setLanguage("en", false);
  sent = [];
  drafts = [];
  refuseLine = "";
  bought = true;
  lastCurrency = "";
  draftsFail = "";
  hold = "";
  held = [];
  notify.mockReset();
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: { body?: string }) => {
      const body = JSON.parse(init?.body ?? "{}");
      const ok = (value: unknown) => Response.json({ value, denied: [] });
      const rows = (all: object[]) => ok({ rows: all, total: all.length });
      const path = url.split("/api/")[1]!.split("?")[0]!;
      const where = JSON.stringify(body.filter ?? []);
      const open = drafts.filter((o) => where.includes(`"${String(o.vendor_id)}"`));
      const isDrafts = path === "purchase_order/search" && where.includes('"draft"');
      if (hold === (isDrafts ? "drafts" : path))
        await new Promise<void>((answer) => held.push(answer));
      if (path === "purchase_order_line/search")
        return rows(
          bought ? [{ id: "l0", order_id: "o0", product_id: "p1", unit_price: 750 }] : [],
        );
      if (path === "purchase_vendor/search")
        return rows([
          { id: "v1", name: "Birch" },
          { id: "v2", name: "Acme" },
        ]);
      if (path === "purchase_order/search") {
        if (isDrafts)
          return draftsFail ? Response.json({ error: draftsFail }, { status: 400 }) : rows(open);
        // A newer order of the product, to another vendor, was cancelled.
        if (!where.includes("cancelled")) return rows([{ id: "o9", vendor_id: "v9" }]);
        return rows([
          { id: "o0", vendor_id: "v1", ordered_on: "2026-01-05", currency: lastCurrency },
        ]);
      }
      if (path.endsWith("/search") || path.endsWith("/list")) return rows([]);
      sent.push([path, body]);
      if (path === "purchase_order/create") {
        const n = sent.filter(([p]) => p === path).length;
        const order = { ...body, id: `o${n}`, number: `PO-0000${8 + n}` };
        drafts = [order, ...drafts];
        return ok(order);
      }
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
  vi.useRealTimers();
});

const settle = async () => act(async () => vi.advanceTimersByTimeAsync(0));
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

describe("the order that takes the line", () => {
  const withVendors = {
    ...purchase,
    models: [...purchase.models, model("purchase_vendor", [field("name")])],
  } as unknown as ModuleMeta;
  const open = (id: string, number: string, vendor_id = "v1", more = {}): Row => ({
    id,
    number,
    vendor_id,
    receive_location_id: "loc1",
    ...more,
  });
  const ready = async () => {
    for (let i = 0; i < 4; i++) await settle();
  };
  const start = async () => {
    await show(item, [inventory, withVendors]);
    await orderMore();
  };
  const release = async () => {
    await act(async () => held.shift()!());
    await ready();
  };
  const go = () => document.querySelector<HTMLButtonElement>("[role=dialog] button.primary")!;
  const press = async () => {
    await act(async () => go().click());
    await ready();
  };
  const enter = async () => {
    await act(async () => document.querySelector<HTMLFormElement>(".sup-form")!.requestSubmit());
    await ready();
  };
  const vendorBox = () => document.querySelector<HTMLInputElement>("#om-vendor")!;
  const choose = async (name: string) => {
    await act(async () => vendorBox().click());
    await ready();
    const option = [...document.querySelectorAll("[role=option]")].find((o) =>
      o.textContent?.includes(name),
    )!;
    await act(async () => {
      option.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, cancelable: true }));
    });
    await ready();
  };
  const quantityBox = () => document.querySelector<HTMLInputElement>("#om-qty")!;
  const quantity = (value: string) =>
    act(async () => {
      const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
      set.call(quantityBox(), value);
      quantityBox().dispatchEvent(new Event("input", { bubbles: true }));
    });
  /** The window comes back to the front, each time a minute later. */
  let away = 0;
  const comeBack = async () => {
    away += 60_000;
    const clock = vi.spyOn(Date, "now").mockReturnValue(Date.now() + away);
    await act(async () => void dispatchEvent(new Event("focus")));
    await ready();
    clock.mockRestore();
  };
  const text = () => document.querySelector("[role=dialog]")?.textContent ?? "";
  const message = () => document.querySelector("[role=alert]")?.textContent ?? null;
  const made = () =>
    sent.filter(([p]) => p === "purchase_order/create").map(([, b]) => b.vendor_id);
  const lines = () =>
    sent.filter(([p]) => p === "purchase_order_line/create").map(([, b]) => b.order_id);
  const line = () => sent.findLast(([p]) => p === "purchase_order_line/create")![1];

  it("is known before anything is sent or said about it", async () => {
    // The newer one is for another place.
    drafts = [
      open("o8", "PO-00008", "v1", { receive_location_id: "loc2" }),
      open("o7", "PO-00007"),
    ];
    hold = "drafts";
    await start();
    await quantity("5");
    expect(text()).toContain("Loading…");
    expect(text()).not.toMatch(/A new draft order is made|PO-/);
    expect(go().getAttribute("aria-disabled")).toBe("true");
    go().focus();
    await press();
    await enter();
    expect(sent).toEqual([]);
    await release();
    expect(text()).toContain("PO-00007");
    expect(go().getAttribute("aria-disabled")).toBeNull();
    expect(document.activeElement).toBe(go());
    await press();
    expect(made()).toEqual([]);
    expect(line()).toMatchObject({ order_id: "o7", quantity: 5 });
  });

  it("is not the one of an earlier answer when a vendor is chosen again", async () => {
    drafts = [open("o7", "PO-00007")];
    await start();
    expect(text()).toContain("PO-00007");
    hold = "drafts";
    await choose("Acme");
    drafts = [];
    await choose("Birch");
    expect(text()).toContain("Loading…");
    expect(text()).not.toContain("PO-00007");
    // The answer about Acme.
    await release();
    expect(text()).toContain("Loading…");
    await release();
    expect(text()).toContain("A new draft order is made");
  });

  it("is a new one, and only one, when the open drafts can't be read, and says why", async () => {
    draftsFail = "The disk is full";
    refuseLine = "unit_price is required";
    await start();
    expect(text()).toContain("Could not load records");
    expect(text()).toContain("The disk is full");
    await press();
    await press();
    expect(made()).toEqual(["v1"]);
    expect(lines()).toEqual(["o1", "o1"]);
  });

  it("is never the one of another vendor, and the one made here for the same", async () => {
    refuseLine = "unit_price is required";
    hold = "purchase_order/create";
    await start();
    await press();
    await choose("Acme");
    hold = "";
    await release();
    expect(vendorBox().value).toBe("Acme");
    expect(text()).toContain("A new draft order is made");
    await press();
    expect(made()).toEqual(["v1", "v2"]);
    expect(lines()).toEqual(["o1", "o2"]);
    // Somebody else has made a newer one for Birch.
    drafts = [open("o8", "PO-00088"), ...drafts];
    await choose("Birch");
    await press();
    expect(made()).toEqual(["v1", "v2"]);
    expect(lines()).toEqual(["o1", "o2", "o1"]);
  });

  it("is made once, with one line, when the form is sent again while it saves", async () => {
    hold = "purchase_order/create";
    await start();
    await enter();
    await enter();
    hold = "";
    while (held.length) await release();
    expect(made()).toEqual(["v1"]);
    expect(lines()).toEqual(["o1"]);
  });

  it("waits for the last order, which gives the vendor and the price", async () => {
    hold = "purchase_order_line/search";
    await start();
    await press();
    expect(message()).toBeNull();
    // The same vendor, chosen by hand.
    await choose("Birch");
    await press();
    expect(sent).toEqual([]);
    await release();
    await press();
    expect(line()).toMatchObject({ unit_price: 750 });
  });

  it("does not take the last price of another vendor or currency", async () => {
    lastCurrency = "USD";
    hold = "purchase_order_line/search";
    await start();
    await choose("Acme");
    await release();
    expect(vendorBox().value).toBe("Acme");
    await press();
    expect(made()).toEqual(["v2"]);
    expect(line()).not.toHaveProperty("unit_price");
    hold = "";
    // An order without a currency is in the one of the instance.
    drafts = [open("o7", "PO-00007")];
    await orderMore();
    await press();
    expect(line()).toMatchObject({ order_id: "o7" });
    expect(line()).not.toHaveProperty("unit_price");
  });

  it("is looked for again on coming back to the window, and what was typed stays", async () => {
    drafts = [open("o7", "PO-00007", "v2")];
    await start();
    await choose("Acme");
    await quantity("5");
    drafts = [];
    await comeBack();
    expect(text()).toContain("A new draft order is made");
    expect([vendorBox().value, quantityBox().value]).toEqual(["Acme", "5"]);
    await press();
    expect(made()).toEqual(["v2"]);
    expect(line()).toMatchObject({ order_id: "o1", quantity: 5 });
  });

  it("is looked for again when it took no line", async () => {
    drafts = [open("o7", "PO-00007")];
    await start();
    drafts = [];
    refuseLine = "no such record";
    await press();
    refuseLine = "";
    await press();
    expect(lines()).toEqual(["o7", "o1"]);
  });

  /** Birch gets the draft o1 here, and its line is refused. */
  const refusedForBirch = async () => {
    refuseLine = "unit_price is required";
    await start();
    await press();
    expect([made(), lines()]).toEqual([["v1"], ["o1"]]);
  };
  /** The next read fails, and the line would be taken now. */
  const thenReadsFail = async () => {
    draftsFail = "The disk is full";
    refuseLine = "";
    await comeBack();
    expect(text()).toContain("The disk is full");
  };

  it("is not the one made here once it is another vendor's, also when a later read fails", async () => {
    await refusedForBirch();
    drafts = [open("o1", "PO-00009", "v2")];
    await choose("Acme");
    expect(text()).toContain("PO-00009");
    await choose("Birch");
    expect(text()).toContain("A new draft order is made");
    await thenReadsFail();
    expect(text()).toContain("A new draft order is made");
    await press();
    expect(made()).toEqual(["v1", "v1"]);
    expect(lines()).toEqual(["o1", "o2"]);
  });

  it("is the one made here as the server has it now: vendor, number and currency", async () => {
    await refusedForBirch();
    drafts = [open("o1", "PO-00010", "v2", { currency: "USD" })];
    // Acme's answer alone says that it is no longer Birch's.
    await choose("Acme");
    draftsFail = "The disk is full";
    await choose("Birch");
    expect(text()).toContain("A new draft order is made");
    await choose("Acme");
    expect(text()).toContain("PO-00010");
    drafts = [open("o1", "PO-00011", "v1", { currency: "USD" })];
    draftsFail = "";
    await choose("Birch");
    await thenReadsFail();
    expect(text()).toContain("PO-00011");
    await press();
    expect(made()).toEqual(["v1"]);
    // The last price was in the currency of the instance.
    expect(line()).toEqual({ order_id: "o1", product_id: "p1", quantity: 8 });
  });

  it("is not the one made here once it is for another place", async () => {
    await refusedForBirch();
    drafts = [open("o1", "PO-00009", "v1", { receive_location_id: "loc2" })];
    await comeBack();
    await thenReadsFail();
    expect(text()).toContain("A new draft order is made");
    await press();
    expect(lines()).toEqual(["o1", "o2"]);
  });

  it("is not the one made here once it is no longer among the vendor's drafts", async () => {
    await refusedForBirch();
    drafts = [];
    await comeBack();
    await thenReadsFail();
    await press();
    expect(lines()).toEqual(["o1", "o2"]);
  });

  it("is still the one made here when an answer can't tell: another vendor's, or a full one", async () => {
    await refusedForBirch();
    // Acme has none; Birch has more than one answer holds.
    await choose("Acme");
    drafts = Array.from({ length: 20 }, (_, i) =>
      open(`x${i}`, `PO-001${10 + i}`, "v1", { receive_location_id: "loc2" }),
    );
    await choose("Birch");
    await thenReadsFail();
    expect(text()).toContain("PO-00009");
    await press();
    expect(made()).toEqual(["v1"]);
    expect(lines()).toEqual(["o1", "o1"]);
  });

  it("is still the one made here when the answer was asked for before it was made", async () => {
    refuseLine = "unit_price is required";
    hold = "purchase_order/create";
    await start();
    await press();
    hold = "drafts";
    await comeBack();
    hold = "";
    const [create, earlier] = held;
    // The earlier answer comes when the order is known, before the dialog has drawn that.
    await act(async () => {
      create!();
      while (!lines().length) await Promise.resolve();
      earlier!();
      for (let i = 0; i < 5; i++) await new Promise((next) => setImmediate(next));
      draftsFail = "The disk is full";
    });
    await ready();
    expect(text()).toContain("PO-00009");
    await press();
    expect(made()).toEqual(["v1"]);
    expect(lines()).toEqual(["o1", "o1"]);
  });

  it("is a new one after a refusal that names the order, when the drafts can't be read", async () => {
    draftsFail = "The disk is full";
    refuseLine =
      "purchase_order o1 can no longer be changed, so no purchase_order_line can be added to it";
    await start();
    await press();
    expect(text()).toContain("A new draft order is made");
    refuseLine = "unit_price is required";
    await press();
    await press();
    expect(made()).toEqual(["v1", "v1"]);
    expect(lines()).toEqual(["o1", "o2", "o2"]);
  });

  it("is not left without its line unseen: the dialog stays open while it saves", async () => {
    refuseLine = "unit_price is required";
    hold = "purchase_order_line/create";
    await start();
    await press();
    await act(async () => button("Cancel")!.click());
    await act(async () => void dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" })));
    await release();
    expect(message()).not.toBeNull();
    await act(async () => button("Cancel")!.click());
    expect(text()).toBe("");
  });
});
