// @vitest-environment jsdom
// A short delivery (U128): the dialog says that receiving closes the order and offers to order the
// missing units again, as a draft order for the same vendor with one line per short line.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage, type ToastAction } from "@obop/ui";
import type { ModuleMeta } from "../../api.ts";
import { DataProvider } from "../../data.tsx";
import { recordExtensions } from "../../extensions.ts";
import "../../registrations/purchase.tsx";
import { ReceiveAction } from "./Receive.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const field = (name: string, kind = "text") => ({ name, kind, class: "none", description: "" });
const model = (name: string, fields: object[] = [], actions: object[] = []) => ({
  name,
  description: "",
  fields,
  actions,
  can_create: true,
});
const meta = {
  id: "purchase",
  name: "Purchase",
  models: [
    model(
      "purchase_order",
      [field("number"), field("state"), { ...field("receive_location_id", "ref"), to: "location" }],
      [{ id: "purchase_order.receive", name: "receive" }],
    ),
    model("purchase_order_line", [field("quantity", "number")]),
  ],
} as unknown as ModuleMeta;

const lines = [
  { id: "l1", order_id: "o1", product_id: "p1", quantity: 300, unit_price: 1000 },
  { id: "l2", order_id: "o1", product_id: "p2", quantity: 40, unit_price: 500 },
];
const order = {
  id: "o1",
  number: "PO-00002",
  state: "confirmed",
  vendor_id: "v1",
  currency: "EUR",
  receive_location_id: "loc1",
};

let container: HTMLDivElement;
let root: Root;
let sent: { url: string; body: Record<string, unknown> }[];
const notify = vi.fn<(text: string, tone?: string, opts?: { action?: ToastAction }) => void>();

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  sent = [];
  notify.mockReset();
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: { body?: string }) => {
      const body = JSON.parse(init?.body ?? "{}");
      const ok = (value: unknown) => Response.json({ value, denied: [] });
      if (url.includes("purchase_order_line/search")) return ok({ rows: lines, total: 2 });
      if (url.includes("/search") || url.includes("/list")) return ok({ rows: [], total: 0 });
      sent.push({ url, body });
      if (url.includes("purchase_order/create")) return ok({ id: "o2", number: "PO-00003" });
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
  [...document.body.querySelectorAll("button")].find((b) => b.textContent?.trim() === name)!;

async function open() {
  await act(async () =>
    root.render(
      <DataProvider
        token="t"
        modules={[meta]}
        apps={[]}
        notify={notify}
        confirm={async () => true}
        linkFor={(m, o) => `#/purchase/${m}/${o?.id ?? ""}`}
      >
        <ReceiveAction model={meta.models[0]!} fields={[]} row={order} busy={false} />
      </DataProvider>,
    ),
  );
  await act(async () => button("Receive goods").click());
  await settle();
}

async function type(id: string, value: string) {
  const input = document.getElementById(`rcv-${id}`) as HTMLInputElement;
  await act(async () => {
    const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    set.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

const creates = () =>
  sent
    .filter((s) => s.url.includes("/create"))
    .map((s) => [s.url.split("/api/")[1]!.split("?")[0], s.body]);

describe("a short delivery", () => {
  it("says it closes the order and orders the missing units again", async () => {
    await open();
    expect(document.body.textContent).not.toContain("Receiving closes this order");
    await type("l1", "250");
    expect(document.body.textContent).toContain(
      "50 units are missing. Receiving closes this order.",
    );
    const box = document.body.querySelector<HTMLInputElement>("input[type=checkbox]")!;
    expect(box.checked).toBe(true);
    expect(box.closest("label")?.textContent).toContain("Order the missing 50 units again");

    await act(async () => button("Receive 290 units").click());
    for (let i = 0; i < 4; i++) await settle();
    expect(creates()).toEqual([
      [
        "purchase_order/create",
        {
          vendor_id: "v1",
          currency: "EUR",
          receive_location_id: "loc1",
          notes: "Rest of PO-00002",
        },
      ],
      [
        "purchase_order_line/create",
        { order_id: "o2", product_id: "p1", quantity: 50, unit_price: 1000 },
      ],
    ]);
    expect(notify).toHaveBeenLastCalledWith(
      "PO-00002 received: 290 units in stock. The rest is ordered again on PO-00003.",
      "ok",
      { action: { label: "Open PO-00003", href: "#/purchase/purchase_order/o2" } },
    );
  });

  it("creates no second order when the box is cleared", async () => {
    await open();
    await type("l2", "0");
    const box = document.body.querySelector<HTMLInputElement>("input[type=checkbox]")!;
    await act(async () => box.click());
    await act(async () => button("Receive 300 units").click());
    for (let i = 0; i < 4; i++) await settle();
    expect(sent.some((s) => s.url.includes("purchase_order/receive"))).toBe(true);
    expect(creates()).toEqual([]);
  });
});

describe("the receipts of a short delivery", () => {
  it("say what was received of what was ordered", async () => {
    const received = [
      { ...lines[0]!, received_quantity: 250 },
      { ...lines[1]!, received_quantity: null },
    ];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string) => {
        const ok = (value: unknown) => Response.json({ value, denied: [] });
        if (url.includes("purchase_order_line/search")) return ok({ rows: received, total: 2 });
        const moves = [250, 40].map((quantity, i) => ({
          id: `m${i}`,
          kind: "receipt",
          state: "done",
          quantity,
        }));
        return ok({ rows: url.includes("inventory_move/search") ? moves : [], total: 2 });
      }),
    );
    const stock = {
      id: "inventory",
      name: "Inventory",
      models: [model("inventory_move", [field("origin")])],
    } as unknown as ModuleMeta;
    const Receipts = recordExtensions.purchase_order!.panels![0]!;
    await act(async () =>
      root.render(
        <DataProvider
          token="t"
          modules={[meta, stock]}
          apps={[]}
          notify={notify}
          confirm={async () => true}
          linkFor={() => null}
        >
          <Receipts
            model={meta.models[0]!}
            fields={[]}
            row={{ ...order, state: "received" }}
            busy={false}
          />
        </DataProvider>,
      ),
    );
    for (let i = 0; i < 3; i++) await settle();
    expect(container.textContent).toContain("290 of 340 units received, 50 missing");
  });
});
