// @vitest-environment jsdom
// An order whose components are not the ones its bill of materials gives for its number of units
// says so; a finished order is not compared. Stock that could not be read is unknown: the order
// calls its components neither short nor in stock, and Finish does not warn.
import { act, createElement, type ComponentType } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { aggregate, search } from "../../api.ts";
import { Components, FinishAction, needsOf } from "./Components.tsx";

vi.mock("../../api.ts", async (original) => ({
  ...(await original<typeof import("../../api.ts")>()),
  search: vi.fn(),
  aggregate: vi.fn(),
}));
const data = vi.hoisted(() => ({
  token: "t",
  mutations: 0,
  models: new Map<string, unknown>(),
  refText: (_: string, id: string) => ({ leg: "Table leg", floor: "Shop floor" })[id] ?? id,
  confirm: vi.fn(async (_question: string, _yes: string) => false),
}));
vi.mock("../../data.tsx", () => ({ useData: () => data }));
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const page = (rows: Record<string, unknown>[]) => ({ rows, total: rows.length, denied: [] });
const answers: Record<string, ReturnType<typeof page>> = {
  manufacturing_order_line: page([{ id: "l1", component_id: "leg", quantity: 4 }]),
  manufacturing_bom: page([{ id: "b1", quantity: 1 }]),
  manufacturing_bom_line: page([{ id: "bl1", component_id: "leg", quantity: 4 }]),
};
const answer = async (_token: string, model: string) => answers[model]! as never;
vi.mocked(search).mockImplementation(answer);
/** What the stock question finds: units by product, or a refusal. */
const stock = (units: Record<string, number> | null) =>
  vi.mocked(aggregate).mockResolvedValue(
    units
      ? {
          groups: Object.entries(units).map(([product_id, n]) => ({
            key: { product_id },
            count: 1,
            measures: { "sum:quantity": n },
          })),
          total: 1,
          denied: [],
        }
      : { error: "Could not reach the server", status: 0 },
  );

const order = { id: "mo1", bom_id: "b1", quantity: 10, state: "confirmed" };

describe("the components of an order", () => {
  it("are compared with the bill of materials for the number of units", async () => {
    const read = await needsOf("t", false, order);
    expect(read?.differs).toEqual([{ component: "leg", used: 4, planned: 40 }]);
  });

  it("are not compared once the order is done", async () => {
    const read = await needsOf("t", false, { ...order, state: "done" });
    expect(read?.differs).toEqual([]);
  });
});

describe("the stock of the components", () => {
  const placed = { ...order, quantity: 1, state: "in_progress", location_id: "floor" };
  const actions = [{ id: "manufacturing_order.finish", title: "Finish" }];
  let host: HTMLDivElement;
  let root: Root;
  beforeEach(() => {
    data.confirm.mockClear();
    host = document.body.appendChild(document.createElement("div"));
    root = createRoot(host);
  });
  afterEach(async () => {
    vi.mocked(search).mockImplementation(answer);
    await act(async () => root.unmount());
    host.remove();
  });

  const settle = () => act(async () => new Promise((r) => setTimeout(r, 0)));
  async function show(part: ComponentType<never>, row: object, more: object = {}) {
    const props = { row, fields: [], model: { actions }, busy: false, ...more };
    await act(async () => root.render(createElement(part, props as never)));
    await settle();
    return host.textContent ?? "";
  }
  async function press(name: string) {
    const button = [...host.querySelectorAll("button")].find((b) => b.textContent?.trim() === name);
    await act(async () => button!.click());
    await settle();
  }
  const may = (...models: string[]) => {
    data.models = new Map(models.map((m) => [m, { model: { can_create: true } }]));
  };
  /** The question Finish asks, and the word on its button. */
  async function asked() {
    await show(FinishAction as never, placed);
    await press("Finish");
    return data.confirm.mock.calls[0]!.slice(0, 2);
  }

  describe.each([
    ["is not open to the person", ["manufacturing_order_line"]],
    ["could not be read", ["manufacturing_order_line", "inventory_item"]],
  ])("that %s", (_, models) => {
    beforeEach(() => {
      may(...models);
      stock(null);
    });

    it("is unknown, not 0", async () => {
      const read = await needsOf("t", models.includes("inventory_item"), placed);
      expect(read?.needs).toEqual([{ component: "leg", needed: 4, onHand: null }]);
    });

    it("is not spoken of on the order", async () => {
      expect(await show(Components as never, placed)).toBe("");
      expect(host.querySelector("section")).toBeNull();
      // What does not depend on the stock is still said.
      const text = await show(Components as never, { ...placed, quantity: 10 });
      expect(text).toContain("differ from the bill of materials for 10 units");
      expect(text).not.toMatch(/short|in stock|Choose a production location/);
    });

    it("gives no warning before Finish", async () => {
      expect(await asked()).toEqual(["Mark production as finished?", "Finish"]);
    });
  });

  it("counts a product without a stock record as 0", async () => {
    may("manufacturing_order_line", "inventory_item");
    stock({});
    const text = await show(Components as never, placed);
    expect(text).toContain("1 of 1 components are short at Shop floor.");
    expect(text).toContain("needs 4, has 0");
    const [question, yes] = await asked();
    expect(question).toContain("Table leg is short at Shop floor.");
    expect(yes).toBe("Finish anyway");
  });

  it("is enough when it was read and covers the order", async () => {
    may("manufacturing_order_line", "inventory_item");
    stock({ leg: 4 });
    expect(await show(Components as never, placed)).toBe(
      "All 1 components are in stock at Shop floor.",
    );
  });

  it("is not asked for without a location, and the location is", async () => {
    may("manufacturing_order_line", "inventory_item");
    const text = await show(Components as never, { ...placed, location_id: null });
    expect(text).toContain("Choose a production location");
  });

  describe("of an order without components", () => {
    const fill = "Add components from the bill of materials";
    const empty = "The bill of materials has no components yet.";
    const alert = () => host.querySelector('[role="alert"]')?.textContent ?? null;
    const bare = { ...placed, state: "draft" };
    const bom = { name: "bom_id" };
    beforeEach(() => {
      may("manufacturing_order_line");
      vi.mocked(search).mockImplementation(async (_, model) =>
        model === "manufacturing_bom" ? (answers[model] as never) : (page([]) as never),
      );
    });

    it("the empty bill of materials is named until another one is chosen", async () => {
      await show(Components as never, bare);
      await press(fill);
      expect(alert()).toBe(empty);
      await show(Components as never, { ...bare, quantity: 3 });
      expect(alert()).toBe(empty);
      // Chosen in the form, not saved yet: the button still reads the saved one.
      const form = { fields: [bom], value: () => "b2" };
      await show(Components as never, bare, form);
      expect(alert()).toBeNull();
      await press(fill);
      expect(alert()).toBe(empty);
      await show(Components as never, { ...bare, bom_id: "b2" }, form);
      expect(alert()).toBeNull();
    });

    it("what the server refused stays until the next try", async () => {
      await show(Components as never, bare);
      const works = vi.mocked(search).getMockImplementation()!;
      vi.mocked(search).mockImplementation(async (token, model, q) =>
        model === "manufacturing_bom"
          ? { error: "the bill is locked", status: 400 }
          : works(token, model, q),
      );
      await press(fill);
      expect(alert()).toContain("the bill is locked");
      await show(Components as never, { ...bare, bom_id: "b2" });
      expect(alert()).toContain("the bill is locked");
      vi.mocked(search).mockImplementation(works);
      await press(fill);
      expect(alert()).toBe(empty);
    });
  });
});
