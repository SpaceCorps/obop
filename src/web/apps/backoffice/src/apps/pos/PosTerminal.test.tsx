// @vitest-environment jsdom
// The register mounted for real, with a fake `fetch` that keeps the sales like the server does:
// the price on the screen is the price that is booked, and a sale whose answer was lost is looked
// up and never booked a second time.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { App } from "../../Chrome.tsx";
import type { ModuleMeta } from "../../api.ts";
import { DataProvider } from "../../data.tsx";
import { PosRegister } from "./PosTerminal.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

type Row = Record<string, unknown> & { id: string };
type Sale = { id: string; state: string; total: number; lines: Record<string, unknown>[] };

let container: HTMLDivElement;
let root: Root;
let said: string[];
let sales: Sale[];
let listPrice: number;
/** The server does the work and the answer is lost on the way back. */
let lose: (command: string) => boolean;
/** The call never reaches the server. */
let cut: (command: string) => boolean;

const MODELS = [
  "pos_session",
  "pos_config",
  "product",
  "pos_order",
  "pos_order_line",
  "pos_payment",
];
const modules: ModuleMeta[] = [
  {
    id: "pos",
    name: "Point of sale",
    models: MODELS.map((name) => ({
      name,
      description: "",
      can_create: true,
      can_update: true,
      can_delete: true,
      actions: [],
      fields: [],
    })),
  },
];

const answer = (value: unknown, status = 200) =>
  new Response(JSON.stringify(status === 200 ? { value, denied: [] } : { error: value }), {
    status,
    headers: { "content-type": "application/json" },
  });
const page = (rows: Row[]) => answer({ rows, total: rows.length });

function serve(command: string, body: Record<string, unknown>): Response {
  const sale = sales.find((s) => s.id === body.id || s.id === body.order_id);
  switch (command) {
    case "pos_session.search":
      return page([{ id: "s1", state: "open", config_id: "c1", cashier: "Ada", opened_on: "" }]);
    case "pos_config.search":
      return page([{ id: "c1", name: "Counter", currency: "EUR" }]);
    case "product.search":
      return page([{ id: "p1", name: "Hammer", list_price_minor: listPrice }]);
    case "pos_order.create": {
      const made = { id: `o${sales.length + 1}`, state: "draft", total: 0, lines: [] };
      sales.push(made);
      return answer({ ...made });
    }
    case "pos_order_line.create": {
      // As the server does: a line without a price takes the list price of that moment.
      const price = typeof body.unit_price === "number" ? body.unit_price : listPrice;
      sale!.lines.push(body);
      sale!.total += price * Number(body.quantity);
      return answer({ id: "l1" });
    }
    case "pos_order.get":
      return answer({ id: sale!.id, state: sale!.state, total: sale!.total });
    case "pos_payment.create":
      return answer({ id: "m1" });
    case "pos_order.pay":
      sale!.state = "paid";
      return answer({});
    case "pos_order.cancel":
      if (sale!.state !== "draft") return answer("a paid sale cannot be cancelled", 409);
      sale!.state = "cancelled";
      return answer({});
    default:
      return answer("not found", 404);
  }
}

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  sessionStorage.clear();
  said = [];
  sales = [];
  listPrice = 2500;
  lose = () => false;
  cut = () => false;
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      const command = String(url).replace(/\?.*$/, "").replace("/api/", "").replace("/", ".");
      if (cut(command)) throw new TypeError("Failed to fetch");
      const reply = serve(command, init?.body ? JSON.parse(String(init.body)) : {});
      if (lose(command)) throw new TypeError("Failed to fetch");
      return reply;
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

const tick = (ms: number) => act(async () => void (await new Promise((r) => setTimeout(r, ms))));
async function until<R>(what: string, f: () => R | null | undefined | false): Promise<R> {
  for (let i = 0; i < 200; i++) {
    const r = f();
    if (r) return r;
    await tick(20);
  }
  throw new Error(`${what} did not come: ${document.body.textContent} | ${said.join(" | ")}`);
}
const nameOf = (b: Element) => (b.getAttribute("aria-label") ?? b.textContent ?? "").trim();
const button = (label: RegExp) =>
  [...document.querySelectorAll("button")].findLast((b) => label.test(nameOf(b)));
async function press(label: RegExp) {
  const b = await until(`the button ${label}`, () => {
    const x = button(label);
    return x && !x.disabled && x;
  });
  await act(async () => b.click());
  await tick(20);
}
const paid = () => sales.filter((s) => s.state === "paid");
const receipt = () => document.querySelector('article[aria-label="Receipt"]')?.textContent ?? "";

async function open() {
  await act(async () => {
    root.render(
      <DataProvider
        token="t"
        modules={modules}
        apps={[]}
        notify={(m) => void said.push(String(m))}
        confirm={async () => true}
        linkFor={() => null}
      >
        <PosRegister app={{ id: "pos" } as unknown as App} go={() => undefined} />
      </DataProvider>,
    );
  });
  await press(/^Add Hammer/);
}
async function pay() {
  await press(/^Pay /);
  await press(/^Complete sale$/);
}

describe("the register books what it shows", () => {
  it("sends the price on the screen, also when the list price changed since", async () => {
    await open();
    listPrice = 2750;
    await pay();
    await until("the receipt", () => receipt());
    expect(paid().map((s) => [s.total, s.lines[0]!.unit_price])).toEqual([[2500, 2500]]);
  });
});

describe("a sale whose answer was lost", () => {
  it("is found paid and finished, not booked a second time", async () => {
    let once = true;
    lose = (c) => c === "pos_order.pay" && once && !(once = false);
    await open();
    await pay();
    await until("the receipt", () => receipt());
    expect(paid()).toHaveLength(1);
    expect(sales).toHaveLength(1);
  });

  it("is looked up at the next press when the line stayed down", async () => {
    let down = false;
    lose = (c) => c === "pos_order.pay" && !down && (down = true);
    cut = (c) => down && (c === "pos_order.cancel" || c === "pos_order.get");
    await open();
    await pay();
    await until("the message", () => said.length);
    expect(said.join()).toContain("it is not known whether the sale was paid");
    expect(receipt()).toBe("");

    down = false;
    lose = () => false;
    await press(/^Complete sale$/);
    await until("the receipt", () => receipt());
    expect(sales).toHaveLength(1);
    expect(paid()).toHaveLength(1);
  });

  it("is cancelled when it was not paid, and can be sold again", async () => {
    let fail = true;
    cut = (c) => c === "pos_order.pay" && fail;
    await open();
    await pay();
    await until("the message", () => said.length);
    fail = false;
    await press(/^Complete sale$/);
    await until("the receipt", () => receipt());
    expect(sales.map((s) => s.state)).toEqual(["cancelled", "paid"]);
  });
});
