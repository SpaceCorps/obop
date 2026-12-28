// @vitest-environment jsdom
// Stock comes in by receiving goods (U131): the empty Stock page says so and offers it first, the
// list has the button, and the new form says an item starts at 0.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { ModelMeta, ModuleMeta } from "../../api.ts";
import type { App } from "../../Chrome.tsx";
import { DataProvider } from "../../data.tsx";
import { modelPageOf } from "../../extensions.ts";
import "../../registrations/inventory.tsx";
import type { Route } from "../../route.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const field = (name: string, kind = "text") => ({
  name,
  kind,
  required: false,
  class: "none",
  description: "",
});
const model = (name: string, fields: object[], more: object = {}) =>
  ({
    name,
    description: "",
    fields,
    actions: [],
    can_create: true,
    can_bulk_create: true,
    can_update: true,
    can_delete: true,
    ...more,
  }) as unknown as ModelMeta;

const item = model("inventory_item", [field("lot"), field("quantity", "number")], {
  plural: "Stock",
});
const move = model("inventory_move", [
  field("product_id"),
  field("quantity", "number"),
  field("to_location_id"),
  field("origin"),
  field("kind"),
]);

const route: Route = {
  app: "inventory",
  model: "inventory_item",
  view: "",
  id: "",
  tab: "",
  st: "",
  page: "",
  section: "",
  full: "",
  field: "",
  week: "",
};

let container: HTMLDivElement;
let root: Root;

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => Response.json({ value: { rows: [], total: 0 }, denied: [] })),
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

const settle = async () => {
  for (let i = 0; i < 6; i++) await act(async () => new Promise((r) => setTimeout(r, 0)));
};

async function open(id = "", of: ModelMeta = item, more: ModelMeta[] = []) {
  const module = { id: "inventory", name: "Inventory", models: [of, move, ...more] } as ModuleMeta;
  const app: App = { id: "inventory", name: "Inventory", color: "#000000", module };
  const StockPage = modelPageOf("inventory_item")!;
  await act(async () =>
    root.render(
      <DataProvider
        token="t"
        modules={[module]}
        apps={[app]}
        notify={() => {}}
        confirm={async () => true}
        linkFor={() => null}
      >
        <StockPage app={app} model={of} route={{ ...route, id }} go={() => {}} />
      </DataProvider>,
    ),
  );
  await settle();
}

/** A stock item names its location, so a location has to exist before there is stock (U164). */
const placed = model(
  "inventory_item",
  [
    { ...field("location_id", "ref"), to: "inventory_location", required: true },
    field("quantity", "number"),
  ],
  { plural: "Stock" },
);
const location = model("inventory_location", [field("name")]);

const buttons = (within: ParentNode) =>
  [...within.querySelectorAll("button")].map((b) => b.textContent ?? "");

describe("the Stock page", () => {
  it("offers Receive goods first when there is no stock", async () => {
    await open();
    const empty = container.querySelector(".empty")!;
    expect(empty.textContent).toContain("Stock comes in when you receive goods.");
    expect(buttons(empty)).toEqual(["Receive goods", "Create the first item", "Import a CSV file"]);
    act(() => empty.querySelector("button")!.click());
    await settle();
    expect(document.querySelector('[role="dialog"]')?.textContent).toContain(
      "Goods that arrived from a supplier",
    );
  });

  it("leads with the first location while there is none to receive goods into", async () => {
    await open("", placed, [location]);
    const empty = container.querySelector(".empty")!;
    expect(buttons(empty)).toEqual(["Create the first location"]);
  });

  it("offers Receive goods once there is a location", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async (input: RequestInfo | URL) =>
        Response.json(
          String(input).includes("/inventory_location/")
            ? { value: { rows: [{ id: "l1", name: "Main" }], total: 1 }, denied: [] }
            : { value: { rows: [], total: 0 }, denied: [] },
        ),
      ),
    );
    await open("", placed, [location]);
    expect(buttons(container.querySelector(".empty")!)[0]).toBe("Receive goods");
  });

  it("says in the new form that an item starts at 0", async () => {
    await open("new");
    expect(document.body.textContent).toContain(
      "A new item starts at 0. Receive goods to fill it.",
    );
  });
});
