// @vitest-environment jsdom
// Duplicating a document copies its lines (U195): the new form says so, and the lines are made
// with the new record. What is only listed on a record's page (its payments) is not copied.
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { FieldMeta, ModelMeta, ModuleMeta, Row, ServerFilter } from "./api.ts";
import type { App } from "./Chrome.tsx";
import { DataProvider } from "./data.tsx";
import { copiedLines } from "./linesCopy.ts";
import { ModelPage } from "./ModelPage.tsx";
import { indexModels } from "./presentation.ts";
import type { Route } from "./route.ts";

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
const model = (name: string, fields: FieldMeta[], extra: Partial<ModelMeta> = {}): ModelMeta => ({
  name,
  description: "",
  can_create: true,
  can_update: true,
  can_delete: true,
  fields,
  actions: [],
  ...extra,
});
const order = model("purchase_order", [field("reference", { required: true })]);
const line = model(
  "purchase_order_line",
  [
    field("order_id", { kind: "ref", to: "purchase_order", required: true }),
    field("description", { required: true }),
    field("quantity", { kind: "number", required: true }),
    field("received_quantity", { kind: "number" }),
    field("amount", { kind: "number", computed: true }),
  ],
  { guard: { children_of: "order_id", mutable_fields: ["received_quantity"] } },
);
const payment = model("payment", [
  field("order_id", { kind: "ref", to: "purchase_order", required: true }),
  field("amount", { kind: "money", required: true }),
]);
const withPayments: ModelMeta = {
  ...order,
  children: [
    { model: "purchase_order_line", via: "order_id", shape: "lines" },
    { model: "payment", via: "order_id", shape: "lines" },
  ],
};
const modules: ModuleMeta[] = [
  { id: "purchase", name: "Purchase", models: [withPayments, line, payment] },
];
const app: App = { id: "purchase", name: "Purchase", color: "#000000", module: modules[0]! };

const lines: Row[] = [
  { id: "l1", order_id: "o1", description: "Bells", quantity: 2, received_quantity: 2, amount: 4 },
  { id: "l2", order_id: "o1", description: "Gloves", quantity: 5, amount: 10 },
];

describe("what a copy of a document copies", () => {
  it("takes its lines, not the records only listed on its page", () => {
    expect(copiedLines(withPayments, indexModels(modules)).map((x) => x.child.name)).toEqual([
      "purchase_order_line",
    ]);
  });
});

let container: HTMLDivElement;
let root: Root;
let sent: { command: string; body: Record<string, unknown> }[];
let notified: string[];
/** What the server says to the lines' bulk create. */
let bulk: () => Response | Promise<Response>;

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  sent = [];
  notified = [];
  bulk = () => Response.json({ value: { ok: true, created: 2 } });
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      const [, name, verb] = /\/api\/(\w+)\/(\w+)/.exec(String(url))!;
      const body = JSON.parse(String(init?.body ?? "{}")) as Record<string, unknown>;
      const table: Row[] =
        name === "purchase_order"
          ? [{ id: "o1", reference: "PO-1" }]
          : name === "purchase_order_line"
            ? lines
            : [];
      if (verb === "create" || verb === "bulk_create")
        sent.push({ command: `${name}.${verb}`, body });
      if (verb === "bulk_create") return bulk();
      if (verb === "create") return Response.json({ value: { ...body, id: "o2" } });
      if (verb === "get")
        return Response.json({ value: table.find((r) => r.id === body.id) ?? { id: body.id } });
      const conds = (body.filter ?? []) as ServerFilter[];
      const hit = table.filter((r) => conds.every((c) => r[c.field] === c.value));
      return Response.json({ value: { rows: hit, total: hit.length } });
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

const until = async (done: () => boolean) => {
  for (let i = 0; i < 300 && !done(); i++)
    await act(async () => {
      await new Promise((next) => setTimeout(next, 20));
    });
};
const click = async (el: HTMLElement | null | undefined) => {
  expect(el).toBeTruthy();
  await act(async () => el!.click());
};
const byText = (selector: string, text: string) =>
  [...document.body.querySelectorAll<HTMLElement>(selector)].find(
    (b) => b.textContent?.trim() === text,
  );

function Page() {
  const [route, setRoute] = useState<Route>({
    app: "purchase",
    model: "purchase_order",
    view: "",
    id: "o1",
    tab: "",
    st: "",
    page: "",
    section: "",
    full: "",
    field: "",
    week: "",
  });
  return (
    <ModelPage
      app={app}
      model={withPayments}
      route={route}
      go={(r) => setRoute({ ...route, id: "", full: "", ...r })}
    />
  );
}

const more = () => document.body.querySelector<HTMLElement>('[aria-label="More actions"]');

/** The original order, open. */
async function open() {
  await act(async () => {
    root.render(
      <DataProvider
        token="t"
        modules={modules}
        apps={[app]}
        notify={(text) => notified.push(text)}
        confirm={async () => true}
        linkFor={() => null}
      >
        <Page />
      </DataProvider>,
    );
  });
  await until(() => !!more());
}

async function duplicate() {
  await open();
  await click(more());
  await click(byText('[role="menuitem"]', "Duplicate"));
  await until(() => !!container.querySelector(".lines-empty")?.textContent?.includes("PO-1"));
}

const create = () => container.querySelector<HTMLButtonElement>('button[type="submit"]');

describe("duplicating a document", () => {
  it("says which lines come with the copy, and makes them with it", async () => {
    await duplicate();
    expect(container.querySelector(".lines-empty")?.textContent).toBe(
      "2 lines are copied from PO-1 when you save.",
    );
    await click(create());
    await until(() => sent.length >= 2);
    expect(sent.map((s) => s.command)).toEqual([
      "purchase_order.create",
      "purchase_order_line.bulk_create",
    ]);
    expect(sent[1]!.body).toEqual({
      mode: "all_or_nothing",
      rows: [
        { order_id: "o2", description: "Bells", quantity: 2 },
        { order_id: "o2", description: "Gloves", quantity: 5 },
      ],
    });
  }, 60_000);

  it("takes no second save while the lines are being made", async () => {
    let release!: () => void;
    const held = new Promise<void>((next) => (release = next));
    bulk = async () => {
      await held;
      return Response.json({ value: { ok: true, created: 2 } });
    };
    await duplicate();
    await click(create());
    await until(() => sent.length >= 2);
    // The order is made, its lines are on their way: neither Create nor Ctrl+S makes another.
    expect(create()?.disabled).toBe(true);
    await act(async () => {
      document.body.dispatchEvent(
        new KeyboardEvent("keydown", { key: "s", ctrlKey: true, bubbles: true }),
      );
    });
    await act(async () => release());
    await until(() => create()?.textContent?.trim() === "Save");
    expect(sent.map((s) => s.command)).toEqual([
      "purchase_order.create",
      "purchase_order_line.bulk_create",
    ]);
  }, 60_000);

  it("asks to save or discard unsaved changes before it copies the order", async () => {
    await open();
    const input = () =>
      document.getElementById("f-purchase_order-reference") as HTMLInputElement | null;
    await until(() => input()?.value === "PO-1");
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(
        input(),
        "PO-1b",
      );
      input()!.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await click(more());
    await click(byText('[role="menuitem"]', "Duplicate"));
    expect(notified).toEqual(["You have unsaved changes. Save or discard them first."]);
    expect(input()?.value).toBe("PO-1b");
    expect(create()?.textContent?.trim()).toBe("Save");
    expect(sent).toEqual([]);
  }, 60_000);

  it("says so when the lines were refused", async () => {
    bulk = () =>
      new Response(
        JSON.stringify({ error: "1 of 2 row(s) are invalid, so nothing was created." }),
        {
          status: 400,
        },
      );
    await duplicate();
    await click(create());
    await until(() => notified.length >= 2);
    expect(notified[1]).toBe(
      "The lines of PO-1 were not copied: 1 of 2 row(s) are invalid, so nothing was created.",
    );
  }, 60_000);
});
