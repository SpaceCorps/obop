// @vitest-environment jsdom
// "Count stock" on a stock item: what the dialog says about a refused count, and until when.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { ModuleMeta } from "../../api.ts";
import { DataProvider } from "../../data.tsx";
import { CountStockAction } from "./CountStock.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const model = (name: string, actions: object[] = []) => ({
  name,
  description: "",
  fields: [],
  actions,
  can_create: true,
});
const inventory = {
  id: "inventory",
  name: "Inventory",
  models: [
    model("inventory_item"),
    model("inventory_move", [{ id: "inventory_move.validate", title: "Validate" }]),
  ],
} as unknown as ModuleMeta;
const item = { id: "i1", product_id: "p1", location_id: "loc1", quantity: 2 };

let container: HTMLDivElement;
let root: Root;
let refuse: string;
let counts: unknown[];

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  refuse = "";
  counts = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: { body?: string }) => {
      if (!url.includes("stock_count/apply"))
        return Response.json({ value: { rows: [], total: 0 }, denied: [] });
      if (refuse) return Response.json({ error: refuse }, { status: 400 });
      counts.push(JSON.parse(init?.body ?? "{}"));
      return Response.json({ value: { quantity: 5 }, denied: [] });
    }),
  );
  container = document.body.appendChild(document.createElement("div"));
  root = createRoot(container);
});
afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
});

const settle = async () => {
  for (let i = 0; i < 4; i++) await act(async () => new Promise((r) => setTimeout(r, 0)));
};
async function press(name: string) {
  const button = [...document.querySelectorAll("button")].find(
    (b) => b.textContent?.trim() === name,
  )!;
  await act(async () => button.click());
  await settle();
}
async function count(value: string) {
  const box = document.querySelector<HTMLInputElement>("#count-qty")!;
  const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
  await act(async () => {
    set.call(box, value);
    box.dispatchEvent(new Event("input", { bubbles: true }));
  });
}
const message = () => document.querySelector("[role=alert]")?.textContent ?? null;

async function open() {
  await act(async () =>
    root.render(
      <DataProvider
        token="t"
        modules={[inventory]}
        apps={[]}
        notify={() => {}}
        confirm={async () => true}
        linkFor={() => null}
      >
        <CountStockAction model={inventory.models[0]!} fields={[]} row={item} busy={false} />
      </DataProvider>,
    ),
  );
  await press("Count stock");
}

describe("the message of a refused count", () => {
  it("goes once the counted number changes", async () => {
    await open();
    await count("");
    await press("Save count");
    expect(message()).toBe("Enter the number of units you counted");
    await count("5");
    expect(message()).toBeNull();
  });

  it("stays when the server refused, until the count is saved again", async () => {
    refuse = "The period is closed";
    await open();
    await count("4");
    await press("Save count");
    expect(message()).toContain("The period is closed");
    await count("5");
    expect(message()).toContain("The period is closed");
    // The next try replaces it, and what that try says goes with the field again.
    await count("");
    await press("Save count");
    expect(message()).toBe("Enter the number of units you counted");
    await count("5");
    expect(message()).toBeNull();
    refuse = "";
    await press("Save count");
    expect(counts).toEqual([{ item: "i1", counted: 5 }]);
  });
});
