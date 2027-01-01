// @vitest-environment jsdom
// The register mounted for real, with a fake `fetch` that keeps the sales like the server does:
// the price on the screen is the price that is booked, and a sale whose answer was lost is looked
// up and never booked a second time.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setInstanceDefaults, setLanguage } from "@obop/ui";
import type { App } from "../../Chrome.tsx";
import { meta, type ModuleMeta } from "../../api.ts";
import { DataProvider } from "../../data.tsx";
import { instantShort } from "../../format.ts";
import { PosRegister } from "./PosTerminal.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

type Row = Record<string, unknown> & { id: string };
type Sale = {
  id: string;
  state: string;
  total: number;
  paid_at?: string;
  lines: Record<string, unknown>[];
};

let container: HTMLDivElement;
let root: Root;
let said: string[];
let sales: Sale[];
let listPrice: number;
/** The server does the work and the answer is lost on the way back. */
let lose: (command: string) => boolean;
/** The call never reaches the server. */
let cut: (command: string) => boolean;
/** The writes of the close dialog, in order. */
let writes: [string, Record<string, unknown>][];
/** The server refuses to close the session. */
let refuseClose: boolean;
/** The currency stored on the till. */
let tillCurrency: string;
/** The currency of `/api/meta`: the one the server gives a new till, and prices are in. */
let serverCurrency: string;
/** No session is open yet: the register asks for one to be opened. */
let noSession: boolean;
/** Cash put into the drawer less cash taken out, as the server counts it (`cash_moved`). */
let moved: number;
/** The VAT rate of the saved sale lines; lines have none when it is not set. */
let taxRate: number | undefined;

const MODELS = [
  "pos_session",
  "pos_config",
  "product",
  "pos_order",
  "pos_order_line",
  "pos_payment",
  "pos_cash_movement",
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
    case "meta":
      return new Response(JSON.stringify({ modules: [], currency: serverCurrency }), {
        headers: { "content-type": "application/json" },
      });
    case "pos_opening.propose":
      return answer({ config: body.config, opening_cash: 10000 });
    case "pos_session.create":
      noSession = false;
      return answer({ id: "s1", state: "open", config_id: "c1" });
    case "pos_session.search":
      if (noSession) return page([]);
      return page([{ id: "s1", state: "open", config_id: "c1", cashier: "Ada", opened_on: "" }]);
    case "pos_config.search":
      return page([{ id: "c1", name: "Counter", currency: tillCurrency }]);
    case "product.search":
      return page([{ id: "p1", name: "Hammer", list_price_minor: listPrice }]);
    case "pos_order.create": {
      const made = {
        id: `o${sales.length + 1}`,
        receipt_number: `R-o${sales.length + 1}`,
        state: "draft",
        total: 0,
        lines: [],
      };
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
      return answer({
        id: sale!.id,
        receipt_number: `R-${sale!.id}`,
        state: sale!.state,
        total: sale!.total,
        paid_at: sale!.paid_at,
      });
    case "pos_order_line.search": {
      // The server computes each line's tax from its rate (pos.toml).
      const of = (body.filter as { value: string }[])[0]!.value;
      return page(
        sales
          .find((s) => s.id === of)!
          .lines.map((l, i) => ({
            id: `l${i}`,
            tax_rate_bp: taxRate,
            tax: taxRate && (Number(l.quantity) * Number(l.unit_price) * taxRate) / (1e4 + taxRate),
          })),
      );
    }
    case "pos_payment.create":
      return answer({ id: "m1" });
    case "pos_order.pay":
      sale!.state = "paid";
      sale!.paid_at = "2026-12-24T13:05:00Z";
      return answer({});
    case "pos_order.cancel":
      if (sale!.state !== "draft") return answer("a paid sale cannot be cancelled", 409);
      writes.push([command, body]);
      sale!.state = "cancelled";
      return answer({});
    case "pos_cash_movement.create":
      writes.push([command, body]);
      moved += (body.kind === "in" ? 1 : -1) * Number(body.amount);
      return answer({ id: "cm1" });
    case "pos_session.get":
      return answer({
        id: "s1",
        opening_cash: 10000,
        cash_moved: moved,
        expected_cash: 12500 + moved,
      });
    case "pos_order.search": {
      const state = (body.filter as { field: string; value: string }[]).find(
        (f) => f.field === "state",
      )!.value;
      return page(
        sales.filter((s) => s.state === state).map((s) => ({ ...s, receipt_number: `R-${s.id}` })),
      );
    }
    case "pos_session.update":
    case "pos_session.close":
      writes.push([command, body]);
      return refuseClose ? answer("closing needs the pos.manager group", 409) : answer({});
    default:
      return answer("not found", 404);
  }
}

/**
 * The currency the server works in, and the one the screens show: the choice under Customize,
 * euros when there is none.
 */
async function currencies(server: string, screen?: string) {
  serverCurrency = server;
  await meta("t");
  await setInstanceDefaults({ currency: screen });
}

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  sessionStorage.clear();
  said = [];
  sales = [];
  writes = [];
  refuseClose = false;
  noSession = false;
  moved = 0;
  taxRate = undefined;
  tillCurrency = "EUR";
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
  await currencies("EUR");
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

async function render() {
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
}
async function open() {
  await render();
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

async function fill(label: RegExp, value: string) {
  const input = await until(`the field ${label}`, () =>
    [...document.querySelectorAll<HTMLInputElement>("input")].find((i) =>
      [...(i.labels ?? [])].some((l) => label.test(l.textContent ?? "")),
    ),
  );
  const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
  await act(async () => {
    set.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await tick(20);
  return input;
}

describe("the receipt and the drawer", () => {
  it("shows no unrelated picture on the payment choices (U025)", async () => {
    await open();
    await press(/^Pay /);
    const methods = document.querySelector('[role="radiogroup"][aria-label="Payment method"]')!;
    expect(methods.querySelectorAll('[role="radio"]')).toHaveLength(3);
    expect(methods.querySelector("svg")).toBeNull();
  });

  it("gives the change back from the last cash payment only", async () => {
    await open();
    await press(/^Pay /);
    await fill(/^Cash received/, "10");
    await press(/by cash$/);
    await fill(/^Cash received/, "20");
    await press(/^Complete sale$/);
    await until("the receipt", () => receipt());
    const rows = [...document.querySelectorAll('article[aria-label="Receipt"] tfoot tr')].map(
      (r) => r.textContent,
    );
    expect(rows.slice(0, 4)).toEqual(["Total€25.00", "Cash€10.00", "Cash€20.00", "Change€5.00"]);
  });

  async function countedDrawer() {
    await open();
    await press(/^Close register$/);
    const input = await until("the count field", () =>
      [...document.querySelectorAll("input")].find((i) =>
        [...(i.labels ?? [])].some((l) => l.textContent?.startsWith("Cash counted")),
      ),
    );
    return input;
  }

  it("asks for the count without filling it in", async () => {
    const input = await countedDrawer();
    expect(input.value).toBe("");
    expect(document.body.textContent).toContain("Count the drawer and type the amount.");
  });

  it("closes with the count in one write, and leaves nothing behind when refused", async () => {
    await countedDrawer();
    await fill(/^Cash counted/, "125");
    refuseClose = true;
    await press(/^Close register$/);
    await until("the refusal", () => said.length);
    expect(writes).toEqual([
      ["pos_session.update", { id: "s1", closing_cash: 12500, state: "closed" }],
    ]);
  });

  it("prints the time, the cashier and the VAT included (U008)", async () => {
    taxRate = 2500;
    await open();
    await pay();
    await until("the receipt", () => receipt());
    expect(receipt()).toContain(`R-o1${instantShort("2026-12-24T13:05:00Z")!.text}Cashier: Ada`);
    const rows = [...document.querySelectorAll('article[aria-label="Receipt"] tfoot tr')].map(
      (r) => r.textContent,
    );
    expect(rows.slice(0, 3)).toEqual(["Total€25.00", "VAT 25 % included€5.00", "Cash€25.00"]);
  });

  const drawerRows = async () => {
    await press(/^Close register$/);
    await until("the drawer", () => document.querySelector(".pos-sum"));
    return [...document.querySelectorAll(".pos-sum > div")].map((r) => r.textContent);
  };

  it("records cash taken out of the drawer with its reason, and counts it (U009)", async () => {
    await open();
    await press(/^Cash in \/ out$/);
    await fill(/^Amount/, "40");
    expect(button(/^Take from the drawer$/)?.disabled).toBe(true);
    await fill(/^Reason/, " Money to the bank ");
    await press(/^Take from the drawer$/);
    await until("the movement", () => writes.length);
    expect(writes).toEqual([
      [
        "pos_cash_movement.create",
        { session_id: "s1", kind: "out", amount: 4000, reason: "Money to the bank" },
      ],
    ]);
    // What the sales took is unchanged; the movement has a line of its own.
    expect(await drawerRows()).toEqual([
      "Sales in this session0",
      "Opening cash€100.00",
      "Cash taken€25.00",
      "Cash in and out\u2212€40.00",
      "Expected in the drawer€85.00",
    ]);
  });

  it("records cash put into the drawer (U009)", async () => {
    await open();
    await press(/^Cash in \/ out$/);
    await press(/^Money in$/);
    await fill(/^Amount/, "12.50");
    await fill(/^Reason/, "Extra change");
    await press(/^Add to the drawer$/);
    await until("the movement", () => writes.length);
    expect(writes[0]![1]).toMatchObject({ kind: "in", amount: 1250 });
  });

  it("has no line for cash in and out when there was none", async () => {
    await open();
    expect((await drawerRows()).join()).not.toContain("Cash in and out");
  });

  it("names the unfinished sales and cancels them before closing", async () => {
    sales.push({ id: "o0", state: "draft", total: 700, lines: [] });
    await countedDrawer();
    await fill(/^Cash counted/, "125");
    await until("the sale", () => document.body.textContent?.includes("R-o0 (€7.00)"));
    expect(button(/^Close register$/)?.disabled).toBe(true);
    await press(/^Cancel unfinished sales$/);
    await press(/^Close register$/);
    await until("the close", () => writes.length > 1);
    expect(writes.map((w) => w[0])).toEqual(["pos_order.cancel", "pos_session.update"]);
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

describe("the currency of a till", () => {
  const shows = (text: string) =>
    until(text, () => document.body.textContent?.includes(text) && document.body.textContent);

  it("sells in the server currency whatever the screens show", async () => {
    await currencies("EUR", "SEK");
    await open();
    await pay();
    await until("the receipt", () => receipt());
    expect(receipt()).toContain("\u20ac25.00");
    expect(paid()).toHaveLength(1);
  });

  it("sells when the server is set to a currency and Customize says nothing", async () => {
    tillCurrency = "SEK";
    await currencies("SEK");
    await open();
    await pay();
    await until("the receipt", () => receipt());
    expect(paid()).toHaveLength(1);
  });

  it("refuses a till of another currency than the server, and names that one", async () => {
    await currencies("SEK");
    await render();
    await shows("This till is set to EUR, but product prices are in SEK, so it cannot sell.");
    expect(button(/^Add Hammer/)).toBeUndefined();
  });

  it("opens a session on a till in the server currency whatever the screens show", async () => {
    noSession = true;
    await currencies("EUR", "SEK");
    await render();
    await until("the button", () => {
      const b = button(/^Open register$/);
      return b && !b.disabled;
    });
    expect(document.body.textContent).not.toContain("cannot sell");
  });

  it("says nothing when the register opens: the till itself is the answer (U024)", async () => {
    noSession = true;
    await currencies("EUR");
    await render();
    await press(/^Open register$/);
    await until("the open session", () => writes.length || !noSession);
    await tick(60);
    expect(said).toEqual([]);
  });

  it("does not open a session on a till in another currency than the server", async () => {
    noSession = true;
    await currencies("SEK");
    await render();
    await shows("This till is set to EUR, but product prices are in SEK, so it cannot sell.");
    expect(button(/^Open register$/)?.disabled).toBe(true);
  });
});
