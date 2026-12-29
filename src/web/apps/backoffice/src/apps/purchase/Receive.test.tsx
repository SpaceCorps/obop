// @vitest-environment jsdom
// A short delivery (U128): the dialog says that receiving closes the order and offers to order the
// missing units again, as a draft order for the same vendor with one line per short line.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage, type ToastAction } from "@obop/ui";
import type { ModuleMeta, Row } from "../../api.ts";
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

async function open(row: Row = order, modules = [meta]) {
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
        <ReceiveAction model={meta.models[0]!} fields={[]} row={row} busy={false} />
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

describe("the message of a refused receipt", () => {
  const stock = {
    id: "inventory",
    name: "Inventory",
    models: [
      model("inventory_location", [field("name")]),
      model("inventory_move", [field("done_on", "date")]),
    ],
  } as unknown as ModuleMeta;
  const purchase = {
    ...meta,
    models: meta.models.map((m) => ({
      ...m,
      fields: m.fields.map((f) => (f.kind === "ref" ? { ...f, to: "inventory_location" } : f)),
    })),
  };
  const nowhere = { ...order, receive_location_id: null };
  /** What the server answers instead, by a part of the address. */
  let refuse: Record<string, string>;

  beforeEach(() => {
    refuse = {};
    const usual = fetch;
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string, init?: RequestInit) => {
        const no = Object.keys(refuse).find((part) => url.includes(part));
        if (no) return Response.json({ error: refuse[no] }, { status: 400 });
        if (url.includes("inventory_location/search"))
          return Response.json({ value: { rows: [{ id: "loc1", name: "Dock" }], total: 1 } });
        return usual(url, init);
      }),
    );
  });

  const message = () => document.body.querySelector("[role=alert]")?.textContent ?? null;
  const receive = async () => {
    const press = [...document.body.querySelectorAll("button")].find((b) =>
      /^Receive [\d,]+ units$/.test(b.textContent?.trim() ?? ""),
    )!;
    await act(async () => press.click());
    for (let i = 0; i < 4; i++) await settle();
  };
  const chooseDock = async () => {
    await act(async () => document.getElementById("rcv-loc")!.click());
    await settle();
    const dock = [...document.body.querySelectorAll("[role=option]")].find((o) =>
      o.textContent?.includes("Dock"),
    )!;
    await act(async () => {
      dock.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, cancelable: true }));
    });
    await settle();
  };

  it("goes once a location is chosen, and not when something else changes", async () => {
    await open(nowhere, [purchase, stock]);
    await receive();
    expect(message()).toBe("Choose where the goods are received");
    await type("l1", "299");
    expect(message()).toBe("Choose where the goods are received");
    await chooseDock();
    expect(message()).toBeNull();
  });

  it("goes once the units of that line are entered, and not when another line changes", async () => {
    await open(nowhere, [purchase, stock]);
    await type("l1", "");
    await receive();
    const units = "Enter the units that arrived for every line (0 when none did)";
    expect(message()).toBe(units);
    await type("l2", "39");
    await chooseDock();
    expect(message()).toBe(units);
    await type("l1", "300");
    expect(message()).toBeNull();
  });

  it("goes once the day of arrival changes", async () => {
    await open(order, [purchase, stock]);
    await type("day", "2999-01-01");
    await receive();
    expect(message()).toBe("The goods cannot have arrived after today");
    await type("l1", "299");
    expect(message()).toBe("The goods cannot have arrived after today");
    await type("day", "2026-01-02");
    expect(message()).toBeNull();
  });

  it("stays when the server refused, until Receive is pressed again", async () => {
    refuse = { "purchase_order/receive": "The period is closed" };
    await open(nowhere, [purchase, stock]);
    // A message of the form first: what the server says after it is not about that field.
    await receive();
    await chooseDock();
    await receive();
    expect(message()).toContain("The period is closed");
    await type("l1", "299");
    await type("day", "2026-01-02");
    await chooseDock();
    expect(message()).toContain("The period is closed");
    refuse = {};
    await receive();
    expect(document.body.querySelector("[role=dialog], dialog")).toBeNull();
  });

  it("stays when the lines could not be read", async () => {
    refuse = { "purchase_order_line/search": "The lines are locked" };
    await open(nowhere, [purchase, stock]);
    expect(message()).toContain("The lines are locked");
    await chooseDock();
    await type("day", "2026-01-02");
    expect(message()).toContain("The lines are locked");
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
