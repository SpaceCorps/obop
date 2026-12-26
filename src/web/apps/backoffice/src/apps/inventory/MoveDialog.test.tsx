// @vitest-environment jsdom
// Goods leaving a place where the product lies in lots: the lot is chosen in the dialog, never
// guessed, and without a choice the move carries none (it then touches only stock without a lot).
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import { MoveDialog } from "./MoveDialog.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const field = (name: string, kind = "text") => ({
  name,
  kind,
  description: "",
  class: "none",
  personal_data: false,
  required: false,
});
const move = {
  name: "inventory_move",
  actions: [{ id: "inventory_move.validate" }],
  fields: [
    field("product_id"),
    field("from_location_id"),
    field("quantity", "number"),
    field("origin"),
    field("lot"),
  ],
};
const run = vi.fn(async (id: string, _body?: object) => ({
  kind: "ok" as const,
  value: id === "inventory_move.create" ? { id: "m1" } : {},
  denied: [] as string[],
}));
const data = {
  token: "t",
  mutations: 0,
  models: new Map([["inventory_move", { model: move, module: { id: "inventory" } }]]),
  run,
  notify: () => {},
  refText: () => "Drill",
  linkTo: () => undefined,
};
vi.mock("../../data.tsx", () => ({
  useData: () => data,
  useRows: () => ({ rows: [{ id: "floor", kind: "internal", name: "Floor", active: true }] }),
}));
vi.mock("../../api.ts", async (original) => ({
  ...(await original<typeof import("../../api.ts")>()),
  search: vi.fn(async () => ({
    rows: [
      { id: "i1", location_id: "floor", lot: "A", quantity: 8 },
      { id: "i2", location_id: "floor", lot: "", quantity: 2 },
    ],
    total: 2,
  })),
}));
// The fields' own inputs are not what is tested: a plain box stands in for each.
vi.mock("../../fields.tsx", () => ({
  FieldInput: (p: { id: string; value: unknown; onChange: (v: string) => void }) => (
    <input id={p.id} value={String(p.value ?? "")} onChange={(e) => p.onChange(e.target.value)} />
  ),
}));

let container: HTMLDivElement;
let root: Root;

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  run.mockClear();
  container = document.body.appendChild(document.createElement("div"));
  root = createRoot(container);
});
afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
});

const inputs = () => [...document.querySelectorAll<HTMLInputElement>("input")];
/** Type into the box of a field of the move, the way a person does. */
async function type(name: string, value: string) {
  const box = inputs().find((i) => i.id.endsWith(name))!;
  const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
  await act(async () => {
    set.call(box, value);
    box.dispatchEvent(new Event("input", { bubbles: true }));
  });
}
const lotSelect = () => document.querySelector<HTMLSelectElement>("#mv-lot");
async function book() {
  const button = [...document.querySelectorAll("button")].find((b) =>
    /write off|scrap/i.test(b.textContent ?? ""),
  )!;
  await act(async () => button.click());
}
const created = () =>
  run.mock.calls.find((c) => c[0] === "inventory_move.create")![1] as Record<string, unknown>;

describe("a write-off where the product lies in lots", () => {
  it("names the chosen lot", async () => {
    await act(async () => root.render(<MoveDialog kind="scrap" onClose={() => {}} />));
    await type("product_id", "drill");
    const select = lotSelect()!;
    expect([...select.options].map((o) => o.textContent)).toEqual(["Without a lot (2)", "A (8)"]);
    await act(async () => {
      select.value = "A";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(document.body.textContent).toContain("On hand here: 8");
    await type("quantity", "3");
    await book();
    expect(created()).toMatchObject({ lot: "A", from_location_id: "floor", quantity: 3 });
  });

  it("carries no lot until one is chosen", async () => {
    await act(async () => root.render(<MoveDialog kind="scrap" onClose={() => {}} />));
    await type("product_id", "drill");
    expect(document.body.textContent).toContain("On hand here: 2");
    await type("quantity", "1");
    await book();
    expect(created()).not.toHaveProperty("lot");
  });
});
