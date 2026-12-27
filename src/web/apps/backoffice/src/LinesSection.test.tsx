// @vitest-environment jsdom
// The lines of a document against a faked server: after a product is picked, what is typed next is
// its quantity (U161: in the table the cursor goes to the quantity and not past it, in the line's
// sheet it leaves the product box for it), and its price is not copied into a document of another
// currency (M093, M023, M050).
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { FieldMeta, ModelMeta, ModuleMeta, Row, ServerFilter } from "./api.ts";
import { DataProvider } from "./data.tsx";
import { LinesSection } from "./LinesSection.tsx";
import { PHONE_QUERY } from "./media.ts";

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
const model = (name: string, fields: FieldMeta[]): ModelMeta => ({
  name,
  description: "",
  can_create: true,
  can_update: true,
  can_delete: true,
  fields,
  actions: [],
});
const product = model("product", [
  field("name", { required: true }),
  field("list_price_minor", { kind: "money" }),
]);
const order = model("purchase_order", [field("note"), field("currency")]);
const line = model("purchase_order_line", [
  field("order_id", { kind: "ref", to: "purchase_order", required: true }),
  field("product_id", { kind: "ref", to: "product", required: true }),
  field("quantity", { kind: "number", required: true }),
  field("unit_price_minor", { kind: "money", required: true }),
  field("received_quantity", { kind: "number" }),
]);
const modules: ModuleMeta[] = [
  { id: "purchase", name: "Purchase", models: [order, line, product] },
];

let rows: Record<string, Row[]>;
let created: Record<string, unknown>[];
let notified: string[];
let container: HTMLDivElement;
let root: Root;

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  rows = {
    product: [{ id: "p1", name: "Brass bell", list_price_minor: 1495 }],
    purchase_order_line: [],
  };
  created = [];
  notified = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      const [, name, verb] = /\/api\/(\w+)\/(\w+)/.exec(String(url))!;
      const body = JSON.parse(String(init?.body ?? "{}")) as Record<string, unknown>;
      const table = (rows[name!] ??= []);
      let value: unknown = null;
      if (verb === "search") {
        const conds = (body.filter ?? []) as ServerFilter[];
        const hit = table.filter((r) => conds.every((c) => r[c.field] === c.value));
        value = { rows: hit, total: hit.length };
      } else if (verb === "create") {
        created.push(body);
        value = { ...body, id: `l${created.length}` };
        table.push(value as Row);
      }
      return new Response(JSON.stringify({ value }));
    }),
  );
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

/** Let the server answer and the animation frames that move the focus run. */
const settle = async () => {
  for (let i = 0; i < 5; i++)
    await act(async () => {
      await new Promise((done) => requestAnimationFrame(() => setTimeout(done, 0)));
    });
};

async function open(currency = "EUR") {
  await act(async () => {
    root.render(
      <DataProvider
        token="t"
        modules={modules}
        apps={[]}
        notify={(text) => notified.push(text)}
        confirm={async () => true}
        linkFor={() => null}
      >
        <LinesSection
          model={order}
          fields={order.fields}
          row={{ id: "po1", currency }}
          creating={false}
          canEdit
          busy={false}
          save={async () => "po1"}
        />
      </DataProvider>,
    );
  });
  await settle();
}

const active = () => document.activeElement as HTMLInputElement;
const setInput = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
async function type(text: string) {
  const el = active();
  await act(async () => {
    setInput.call(el, text);
    el.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await settle();
}
async function press(key: string) {
  await act(async () => {
    active().dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
  });
  await settle();
}
const addLine = async () => {
  const add = [...document.body.querySelectorAll("button")].find(
    (b) => b.textContent?.trim() === "Add a line",
  )!;
  await act(async () => add.click());
  await settle();
};

describe("after a product is picked in a line", () => {
  it("in the table, the quantity is focused and selected, and Enter saves it", async () => {
    await open();
    await addLine();
    expect(active().getAttribute("role")).toBe("combobox");
    await type("bras");
    await press("Enter");
    expect(active().id).toBe("ln-purchase_order_line-new-1-quantity");
    expect([active().selectionStart, active().selectionEnd]).toEqual([0, active().value.length]);
    await type("2");
    await press("Enter");
    expect(created.map((c) => [c.product_id, c.quantity])).toEqual([["p1", 2]]);
  });

  it("in the line's sheet, the cursor leaves the product box for the quantity", async () => {
    vi.stubGlobal("matchMedia", (query: string) => ({
      matches: query === PHONE_QUERY,
      addEventListener: () => {},
      removeEventListener: () => {},
    }));
    await open();
    await addLine();
    expect(active().getAttribute("role")).toBe("combobox");
    await type("bras");
    await press("Enter");
    expect(active().id).toMatch(/-quantity$/);
    expect([active().selectionStart, active().selectionEnd]).toEqual([0, active().value.length]);
    await type("2");
    await press("Enter");
    const save = [...document.body.querySelectorAll("button")].find(
      (b) => b.textContent?.trim() === "Add",
    )!;
    await act(async () => save.click());
    await settle();
    expect(created.map((c) => [c.product_id, c.quantity])).toEqual([["p1", 2]]);
  });
});

describe("the price of a picked product", () => {
  const price = () =>
    document.getElementById("ln-purchase_order_line-new-1-unit_price_minor") as HTMLInputElement;

  it("is copied into a document of its own currency", async () => {
    await open();
    await addLine();
    await type("bras");
    await press("Enter");
    expect(price().value).toBe("14.95");
    expect(notified).toEqual([]);
  });

  it("is left for the person in a document of another currency, and says why", async () => {
    await open("SEK");
    await addLine();
    await type("bras");
    await press("Enter");
    expect(price().value).toBe("");
    expect(notified).toEqual([
      "The price to copy is in EUR, but this record is in SEK. Enter the price in SEK.",
    ]);
  });
});
