// @vitest-environment jsdom
// The lines of a document against a faked server: after a product is picked, what is typed next is
// its quantity (U161: in the table the cursor goes to the quantity and not past it, in the line's
// sheet it leaves the product box for it), its price is not copied into a document of another
// currency (M093, M023, M050), and a name typed in its picker is never dropped unsaid (U194).
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vite-plus/test";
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
  // As the packages declare a line's price.
  field("unit_price_minor", {
    kind: "money",
    required: true,
    fill_from: "product_id.list_price_minor",
    ui: { currency_from: "order_id.currency" },
  }),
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

/** Press somewhere else on the page, as a person does: the press first, then the focus. */
async function leaveTo(el: HTMLElement) {
  await act(async () => {
    el.dispatchEvent(new MouseEvent("mousedown", { bubbles: true }));
  });
  await act(async () => el.focus());
  await settle();
}

// The picker loads the dialog's form on first use. It is loaded here first, so that no test waits
// for its modules to be compiled, which takes long on a busy machine.
beforeAll(async () => {
  await import("./RecordPanel.tsx");
}, 120_000);

/** Wait for the dialog and the server, by the clock and not by a count of turns. */
const until = async (done: () => boolean) => {
  for (const end = Date.now() + 20_000; !done() && Date.now() < end;)
    await act(async () => {
      await new Promise((next) => setTimeout(next, 20));
    });
};

/** A phone: the lines are cards and a line is typed in its sheet. */
const onPhone = () =>
  vi.stubGlobal("matchMedia", (query: string) => ({
    matches: query === PHONE_QUERY,
    addEventListener: () => {},
    removeEventListener: () => {},
  }));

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
    onPhone();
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

  it("in the line's sheet, after Create and edit the cursor goes to the quantity", async () => {
    onPhone();
    await open();
    await addLine();
    await type("Frame");
    const option = [...document.body.querySelectorAll('[role="option"]')].find((o) =>
      o.textContent?.includes("Create and edit"),
    )!;
    await act(async () => {
      option.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, cancelable: true }));
    });
    const create = () =>
      [...document.body.querySelectorAll<HTMLButtonElement>(".rp-stack button")].find(
        (b) => b.textContent?.trim() === "Create",
      );
    await until(() => !!create());
    await act(async () => create()!.click());
    await until(() => !document.body.querySelector(".rp-stack"));
    await settle();
    expect(active().id).toMatch(/-quantity$/);
  }, 60_000);

  it("in the table, a press on another cell picks the only match and keeps the cursor there", async () => {
    await open();
    await addLine();
    const box = active();
    await type("bras");
    const price = document.getElementById("ln-purchase_order_line-new-1-unit_price_minor")!;
    await leaveTo(price);
    expect(box.value).toBe("Brass bell");
    expect(active()).toBe(price);
  });

  it("in the line's sheet, a press on another field keeps the cursor there", async () => {
    onPhone();
    await open();
    await addLine();
    const box = active();
    await type("bras");
    const price = document.querySelector<HTMLElement>('.lines-sheet [id$="-unit_price_minor"]')!;
    await leaveTo(price);
    expect(box.value).toBe("Brass bell");
    expect(active()).toBe(price);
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

describe("the lines of a locked document", () => {
  const paid = (message?: string): ModelMeta => ({
    ...model("pos_order", [field("state", { kind: "select", options: ["draft", "paid"] })]),
    guard: {
      immutable_when: { field: "state", values: ["paid"] },
      ...(message ? { message } : {}),
    },
  });
  const paidLine: ModelMeta = {
    ...model("pos_order_line", [
      field("order_id", { kind: "ref", to: "pos_order", required: true }),
      field("quantity", { kind: "number" }),
    ]),
    guard: { children_of: "order_id" },
  };

  async function openPaid(parent: ModelMeta) {
    await act(async () => {
      root.render(
        <DataProvider
          token="t"
          modules={[{ id: "pos", name: "POS", models: [parent, paidLine] }]}
          apps={[]}
          notify={(text) => notified.push(text)}
          confirm={async () => true}
          linkFor={() => null}
        >
          <LinesSection
            model={parent}
            fields={parent.fields}
            row={{ id: "o1", state: "paid" }}
            creating={false}
            canEdit
            busy={false}
            save={async () => "o1"}
          />
        </DataProvider>,
      );
    });
    await settle();
  }

  it("leaves the sentence of the record's banner to the banner (U011, U216)", async () => {
    await openPaid(paid("A paid sale cannot be changed. Refund it to reverse it."));
    expect(container.querySelector(".lines-lock")?.textContent).toContain("Locked");
    expect(container.textContent).not.toContain("Refund it to reverse it.");
  });

  it("says it for the lines when the record's banner says something else", async () => {
    await openPaid(paid());
    expect(container.querySelector(".lines-locknote")?.textContent).toBe(
      "These lines cannot be changed in this state of the order.",
    );
  });
});

describe("a product typed into a line and not picked", () => {
  const elsewhere = () => {
    const el = document.createElement("input");
    document.body.append(el);
    return el;
  };

  it("keeps the text and the line unsaved until one is chosen", async () => {
    rows.product!.push({ id: "p2", name: "Brass bowl", list_price_minor: 995 });
    await open();
    await addLine();
    const box = active();
    await type("bras");
    await leaveTo(elsewhere());
    expect(box.value).toBe("bras");
    expect(created).toEqual([]);
    expect(notified).toEqual(["“bras” is not chosen yet: pick it from the list or create it"]);
  });

  it("picks the only match and leaves the focus where the person went", async () => {
    await open();
    await addLine();
    await type("bras");
    const out = elsewhere();
    await leaveTo(out);
    expect(created.map((c) => [c.product_id, c.quantity])).toEqual([["p1", 1]]);
    expect(active()).toBe(out);
  });

  it("takes a saved line's red mark back with the text", async () => {
    rows.purchase_order_line!.push({
      id: "l1",
      order_id: "po1",
      product_id: "p1",
      quantity: 1,
      unit_price_minor: 100,
    });
    await open();
    const box = document.querySelector<HTMLInputElement>('[data-line="l1"] [role="combobox"]')!;
    await leaveTo(box);
    await type("zzz");
    const out = elsewhere();
    await leaveTo(out);
    expect(box.getAttribute("aria-invalid")).toBe("true");
    await leaveTo(box);
    await press("Escape");
    expect(box.value).toBe("Brass bell");
    expect(box.getAttribute("aria-invalid")).toBeNull();
  });

  it("lets an empty new line go again once the text is taken back with Escape", async () => {
    await open();
    await addLine();
    const box = active();
    await type("zzz");
    const out = elsewhere();
    await leaveTo(out);
    expect(box.value).toBe("zzz");
    await leaveTo(box);
    await press("Escape");
    expect(box.value).toBe("");
    await leaveTo(out);
    expect(document.querySelector('[data-line="new-1"]')).toBeNull();
    expect(created).toEqual([]);
  });
});

describe("the row buttons on a touch screen", () => {
  it("have the room of two 44 px buttons", async () => {
    vi.stubGlobal("matchMedia", (query: string) => ({
      matches: query === "(pointer: coarse)",
      addEventListener: () => {},
      removeEventListener: () => {},
    }));
    rows.purchase_order_line = [
      { id: "l0", order_id: "po1", product_id: "p1", quantity: 2, unit_price_minor: 100 },
    ];
    await open();
    const cols = [...container.querySelectorAll<HTMLElement>(".lines-table col")];
    expect(cols.at(-1)?.style.inlineSize).toBe("90px");
  });
});
