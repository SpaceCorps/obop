// @vitest-environment jsdom
// The picker of a ref field (inputs/RefPicker.tsx) against a faked server: what the keys do, what
// is made from a typed name, and what becomes of a name that was typed but not picked.
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { FieldMeta, ModelMeta, ModuleMeta, Row, ServerFilter } from "../api.ts";
import { DataProvider } from "../data.tsx";
import { FieldFormProvider } from "./form.ts";
import type { Edit } from "../edit.ts";
import { RefPicker } from "./RefPicker.tsx";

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
  can_delete: false,
  fields,
  actions: [],
});
const product = model("product", [
  field("name", { required: true }),
  field("list_price_minor", { kind: "money" }),
]);
const order = model("sale_order_line", [field("product_id", { kind: "ref", to: "product" })]);
const modules: ModuleMeta[] = [{ id: "product", name: "Products", models: [product, order] }];

let rows: Record<string, Row[]>;
let sent: { command: string; body: Record<string, unknown> }[];
let picked: Edit[];
let notified: string[];
let container: HTMLDivElement;
let root: Root;

function answer(command: string, body: Record<string, unknown>): unknown {
  const [name, verb] = command.split("/") as [string, string];
  const table = (rows[name] ??= []);
  if (verb === "search") {
    const conds = (body.filter ?? []) as ServerFilter[];
    const hit = table.filter((r) =>
      conds.every((c) => {
        const v = r[c.field];
        if (c.op === "contains")
          return String(v ?? "")
            .toLowerCase()
            .includes(String(c.value).toLowerCase());
        if (c.op === "ne") return v !== c.value;
        return v === c.value;
      }),
    );
    return { rows: hit, total: hit.length };
  }
  if (verb === "create") {
    const row = { ...body, id: `${name}-${table.length + 1}` } as Row;
    table.push(row);
    return row;
  }
  return table.find((r) => r.id === body.id) ?? null;
}

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  rows = {
    product: [
      { id: "p1", name: "Brass bell", list_price_minor: 1495 },
      { id: "p2", name: "Copper pan" },
    ],
  };
  sent = [];
  picked = [];
  notified = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      const command = /\/api\/([\w/]+)/.exec(String(url))![1]!;
      const body = JSON.parse(String(init?.body ?? "{}")) as Record<string, unknown>;
      if (!command.endsWith("/search")) sent.push({ command, body });
      // A record called "Refused" breaks a rule of the server's.
      if (command.endsWith("/create") && body.name === "Refused")
        return new Response(
          JSON.stringify({ error: "A device category needs an asset threshold" }),
          { status: 400 },
        );
      return new Response(JSON.stringify({ value: answer(command, body) }));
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

const settle = async () => {
  for (let i = 0; i < 5; i++)
    await act(async () => {
      await new Promise((done) => setTimeout(done, 0));
    });
};

function Host({ start, autoFocus }: { start: Edit; autoFocus?: boolean }) {
  const [value, setValue] = useState<Edit>(start);
  return (
    <form>
      <RefPicker
        field={order.fields[0]!}
        value={value}
        autoFocus={autoFocus}
        onChange={(v) => {
          picked.push(v);
          setValue(v);
        }}
      />
      <input aria-label="after" />
    </form>
  );
}

async function show(start: Edit = "", autoFocus = false) {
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
        <Host start={start} autoFocus={autoFocus} />
      </DataProvider>,
    );
  });
  await settle();
}

const box = () => container.querySelector<HTMLInputElement>('[role="combobox"]')!;
const options = () => [...container.querySelectorAll('[role="option"]')];
const selected = () =>
  container.querySelector('[role="option"][aria-selected="true"]')?.textContent ?? "";

const focus = async (el: HTMLElement = box()) => {
  await act(async () => el.focus());
  await settle();
};
const setInput = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
async function type(text: string) {
  await act(async () => {
    setInput.call(box(), text);
    box().dispatchEvent(new Event("input", { bubbles: true }));
  });
  await settle();
}
async function press(...keys: string[]) {
  for (const key of keys) {
    await act(async () => {
      box().dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
    });
    await settle();
  }
}
const creates = () => sent.filter((s) => s.command.endsWith("/create"));
/** Press the mouse on the option whose text holds `text`, as a click does. */
async function click(text: string) {
  const option = options().find((o) => o.textContent?.includes(text))!;
  await act(async () => {
    option.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, cancelable: true }));
  });
  await settle();
}

describe("arrow down and Enter at the last record", () => {
  it("stays on the record the first time, so one arrow too many makes nothing", async () => {
    await show();
    await focus();
    await type("bra");
    expect(selected()).toContain("Brass bell");
    await press("ArrowDown");
    expect(selected()).toContain("Brass bell");
    await press("Enter");
    expect(picked.at(-1)).toBe("p1");
    expect(creates()).toEqual([]);
  });

  it("goes on to Create at the second press", async () => {
    await show();
    await focus();
    await type("bra");
    await press("ArrowDown", "ArrowDown");
    expect(selected()).toContain("Create “bra”");
    await press("Enter");
    expect(creates().map((c) => c.body)).toEqual([{ name: "bra" }]);
  });

  it("stops again after ArrowUp and after typing", async () => {
    await show();
    await focus();
    await type("bra");
    await press("ArrowDown", "ArrowUp", "ArrowDown");
    expect(selected()).toContain("Brass bell");
    await press("ArrowDown", "ArrowDown", "ArrowUp", "ArrowUp");
    await type("bras");
    await press("ArrowDown");
    expect(selected()).toContain("Brass bell");
    expect(options().length).toBeGreaterThan(1);
  });
});

describe("Create when a record of that name exists already", () => {
  it("picks the one a colleague made after the list was read", async () => {
    await show();
    rows.product!.push({ id: "p9", name: "Machines" });
    await focus();
    await type("machines ");
    await click("Create “machines”");
    expect(creates()).toEqual([]);
    expect(picked.at(-1)).toBe("p9");
    expect(box().value).toBe("Machines");
  });

  it("makes nothing and offers them when there are several", async () => {
    await show();
    rows.product!.push({ id: "p8", name: "Machines" }, { id: "p9", name: "Machines" });
    await focus();
    await type("Machines");
    await click("Create “Machines”");
    expect(creates()).toEqual([]);
    expect(picked).toEqual([]);
    expect(options().filter((o) => o.textContent === "Machines")).toHaveLength(2);
  });

  it("restores an archived one after a yes", async () => {
    await show();
    rows.product!.push({ id: "p9", name: "Machines", active: false });
    await focus();
    await type("Machines");
    await click("Create “Machines”");
    expect(sent).toEqual([{ command: "product/update", body: { id: "p9", active: true } }]);
    expect(picked.at(-1)).toBe("p9");
  });
});

describe("the price a pick fills into a record", () => {
  const quote = model("expense", [
    field("currency"),
    field("product_id", { kind: "ref", to: "product" }),
    field("price_minor", { kind: "money", fill_from: "product_id.list_price_minor" }),
  ]);
  let filled: Record<string, Edit>[];

  function Priced({ currency }: { currency: string }) {
    const [value, setValue] = useState<Edit>("");
    return (
      <FieldFormProvider value={{ model: quote, peek: () => "", fill: (v) => filled.push(v) }}>
        <RefPicker field={quote.fields[1]!} value={value} currency={currency} onChange={setValue} />
      </FieldFormProvider>
    );
  }

  async function pickBell(currency: string) {
    filled = [];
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
          <Priced currency={currency} />
        </DataProvider>,
      );
    });
    await settle();
    await focus();
    await type("bras");
    await press("Enter");
  }

  it("is copied in the same currency", async () => {
    await pickBell("EUR");
    expect(filled).toEqual([{ price_minor: "14.95" }]);
    expect(notified).toEqual([]);
  });

  it("is left for the person in another currency, and says why", async () => {
    await pickBell("SEK");
    expect(filled).toEqual([]);
    expect(notified).toEqual([
      "The price to copy is in EUR, but this record is in SEK. Enter the price in SEK.",
    ]);
  });
});

// The picker loads the dialog's form on first use. It is loaded here first, so that no test waits
// for its modules to be compiled, which takes long on a busy machine.
beforeAll(async () => {
  await import("../RecordPanel.tsx");
}, 120_000);

/** Wait for the dialog and the server, by the clock and not by a count of turns. */
const until = async (done: () => boolean) => {
  for (const end = Date.now() + 20_000; !done() && Date.now() < end;)
    await act(async () => {
      await new Promise((next) => setTimeout(next, 20));
    });
};

describe("a line added in the dialog of a record made from a picker", () => {
  const bom = model("bom", [field("name", { required: true })]);
  const bomLine = model("bom_line", [
    field("bom_id", { kind: "ref", to: "bom", required: true }),
    field("component_id", { kind: "ref", to: "product" }),
    field("quantity", { kind: "number", required: true }),
  ]);
  const making = model("production", [field("bom_id", { kind: "ref", to: "bom" })]);

  const dialog = () => document.body.querySelector<HTMLElement>('[role="dialog"]');
  const button = (text: string) =>
    [...(dialog()?.querySelectorAll("button") ?? [])].find((b) => b.textContent?.trim() === text);

  function Made() {
    const [value, setValue] = useState<Edit>("");
    return (
      <RefPicker
        field={making.fields[0]!}
        value={value}
        onChange={(v) => {
          picked.push(v);
          setValue(v);
        }}
      />
    );
  }

  it("keeps the dialog open on the saved record, with the new line in it", async () => {
    await act(async () => {
      root.render(
        <DataProvider
          token="t"
          modules={[{ id: "make", name: "Make", models: [bom, bomLine, product, making] }]}
          apps={[]}
          notify={(text) => notified.push(text)}
          confirm={async () => true}
          linkFor={() => null}
        >
          <Made />
        </DataProvider>,
      );
    });
    await settle();
    await focus();
    await type("Frame");
    await click("Create and edit…");
    await until(() => !!button("Add a line"));
    await act(async () => button("Add a line")!.click());
    await until(() => !!dialog()?.querySelector('[data-line="new-1"]'));
    expect(picked).toEqual(["bom-1"]);
    // The dialog is still there, and the line is in it (`?.` on a closed one would pass).
    expect(dialog()).not.toBeNull();
    expect(dialog()!.querySelector('[data-line="new-1"]')).not.toBeNull();
    expect(sent.filter((s) => s.command === "bom/create")).toHaveLength(1);
  }, 60_000);
});

describe("Create when the name is not enough", () => {
  const resource = model("resource", [
    field("name", { required: true }),
    field("kind", { kind: "select", required: true, options: ["room", "tool"] }),
  ]);
  const category = model("category", [field("name", { required: true })]);
  const booking = model("booking", [
    field("resource_id", { kind: "ref", to: "resource" }),
    field("category_id", { kind: "ref", to: "category" }),
  ]);

  const dialog = () => document.body.querySelector<HTMLElement>('[role="dialog"]');

  async function pickerOf(f: FieldMeta) {
    await act(async () => {
      root.render(
        <DataProvider
          token="t"
          modules={[{ id: "make", name: "Make", models: [resource, category, booking] }]}
          apps={[]}
          notify={(text) => notified.push(text)}
          confirm={async () => true}
          linkFor={() => null}
        >
          <RefPicker field={f} value="" onChange={() => {}} />
        </DataProvider>,
      );
    });
    await settle();
    await focus();
  }

  it("opens the form at once, sending nothing, when something else is required", async () => {
    await pickerOf(booking.fields[0]!);
    await type("Bay 98");
    await click("Create “Bay 98”");
    await until(() => !!dialog()?.querySelector("form"));
    expect(dialog()?.querySelector<HTMLInputElement>("#f-resource-name")?.value).toBe("Bay 98");
    expect(creates()).toEqual([]);
    expect(notified).toEqual([]);
  }, 60_000);

  it("says in the form why the server refused it, not in a passing message", async () => {
    await pickerOf(booking.fields[1]!);
    await type("Refused");
    await click("Create “Refused”");
    await until(() => !!dialog()?.textContent?.includes("asset threshold"));
    expect(dialog()?.textContent).toContain("A device category needs an asset threshold");
    expect(notified).toEqual([]);
  }, 60_000);
});

describe("the form of a new record, when it is closed without saving", () => {
  const dialog = () => document.body.querySelector<HTMLElement>('[role="dialog"]');

  function Keeping() {
    const [value, setValue] = useState<Edit>("p1");
    const [kept, setKept] = useState<string | undefined>(undefined);
    return (
      <RefPicker
        field={order.fields[0]!}
        value={value}
        kept={kept}
        onKeep={(text) => setKept(text ?? undefined)}
        onChange={setValue}
      />
    );
  }

  it("takes the typed name with it, so the picker shows what it showed before", async () => {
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
          <Keeping />
        </DataProvider>,
      );
    });
    await settle();
    await focus();
    await type("Never made");
    await click("Create and edit…");
    await until(() => !!dialog()?.querySelector("form"));
    await act(async () => {
      document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    await until(() => !dialog());
    expect(box().value).toBe("Brass bell");
  }, 60_000);
});

describe("a picker the form focuses on opening", () => {
  it("keeps its list shut until a key or a click asks for it", async () => {
    await show("", true);
    expect(document.activeElement).toBe(box());
    expect(options()).toEqual([]);
    await press("ArrowDown");
    expect(options().length).toBeGreaterThan(0);
  });

  it("opens it at once for a person who goes there later", async () => {
    await show("", true);
    await act(async () => box().blur());
    await focus();
    expect(options().length).toBeGreaterThan(0);
  });
});

describe("a list with no record at all (U164)", () => {
  it("says so before anything is typed, rather than 'No match'", async () => {
    rows.product = [];
    await show();
    await focus();
    expect(container.querySelector(".rp-empty")?.textContent).toBe("No products yet");
  });
});

describe("a list longer than the picker shows (U132)", () => {
  it("is in the order of the names and says how many more there are", async () => {
    rows.product = Array.from({ length: 60 }, (_, i) => ({
      id: `p${i + 1}`,
      name: `Item ${String(60 - i).padStart(2, "0")}`,
    }));
    await show("p1");
    await focus();
    await press("ArrowDown");
    const names = options()
      .map((o) => o.textContent ?? "")
      .filter((n) => n.includes("Item"));
    expect(names[0]).toContain("Item 01");
    // The record chosen now stays in the list, though its name sorts last.
    expect(names.some((n) => n.includes("Item 60"))).toBe(true);
    expect(container.querySelector(".rp-pop")?.textContent).toContain(
      "50 of 60. Type to find the others.",
    );
  });
});
