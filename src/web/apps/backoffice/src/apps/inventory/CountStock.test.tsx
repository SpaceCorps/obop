// @vitest-environment jsdom
// "Count stock" on a stock item: what the dialog says about a refused count, and until when, and
// that a count is sent once, however often Enter is pressed.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { ModuleMeta } from "../../api.ts";
import { DataProvider, useRows } from "../../data.tsx";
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
/** Set while the answers of the server are held back: `count` those to a count, `list` the lists. */
let hold: { count?: Promise<void>; list?: Promise<void> };

beforeEach(async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  provideCatalogue("en", {});
  await setLanguage("en", false);
  refuse = "";
  counts = [];
  hold = {};
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: { body?: string }) => {
      if (!url.includes("stock_count/apply")) {
        await hold.list;
        return Response.json({ value: { rows: [], total: 0 }, denied: [] });
      }
      const why = refuse;
      if (!why) counts.push(JSON.parse(init?.body ?? "{}"));
      await hold.count;
      if (why) return Response.json({ error: why }, { status: 400 });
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
  vi.useRealTimers();
});

const settle = async () => {
  for (let i = 0; i < 4; i++) await act(async () => vi.advanceTimersByTimeAsync(0));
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
/** What Enter in the box does in a browser, so many times before the screen is drawn again. */
async function enter(times = 1) {
  const form = document.querySelector<HTMLInputElement>("#count-qty")!.form!;
  await act(async () => {
    for (let i = 0; i < times; i++) form.requestSubmit();
  });
  await settle();
}
const saveButton = () => document.querySelector<HTMLButtonElement>("[role=dialog] button.primary")!;
const message = () => document.querySelector("[role=alert]")?.textContent ?? null;

/** The list the stock item was opened from: its rows are read again after a count. */
function ItemList() {
  useRows("inventory_item");
  return null;
}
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
        <ItemList />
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

describe("Enter while a count is being saved", () => {
  const saved = [{ item: "i1", counted: 5 }];

  it("sends the count once", async () => {
    let answer = () => {};
    hold.count = new Promise((done) => (answer = done));
    await open();
    await count("5");
    await enter();
    await enter();
    await count("6");
    await enter();
    expect(counts).toEqual(saved);
    answer();
    await settle();
    expect(counts).toEqual(saved);
    expect(document.querySelector("#count-qty")).toBeNull();
  });

  it("sends it once when the second Enter comes before the button is drawn busy", async () => {
    await open();
    await count("5");
    await enter(2);
    expect(counts).toEqual(saved);
  });

  it("sends nothing more while the lists are read again after it", async () => {
    await open();
    await count("5");
    let answer = () => {};
    hold.list = new Promise((done) => (answer = done));
    await enter();
    // Saved, and the dialog waits for the lists: neither Enter nor the button counts again.
    expect(counts).toEqual(saved);
    expect(saveButton().disabled).toBe(true);
    await enter();
    expect(counts).toEqual(saved);
    answer();
    await settle();
    expect(document.querySelector("#count-qty")).toBeNull();
  });

  it("lets the person try again after a refusal", async () => {
    refuse = "The period is closed";
    await open();
    await count("5");
    await enter();
    expect(message()).toContain("The period is closed");
    expect(saveButton().disabled).toBe(false);
    refuse = "";
    await enter();
    expect(counts).toEqual(saved);
    expect(document.querySelector("#count-qty")).toBeNull();
  });
});

describe("stock that changes while the dialog is open", () => {
  const draw = (quantity: number) =>
    act(async () =>
      root.render(
        <DataProvider
          token="t"
          modules={[inventory]}
          apps={[]}
          notify={() => {}}
          confirm={async () => true}
          linkFor={() => null}
        >
          <CountStockAction
            model={inventory.models[0]!}
            fields={[]}
            row={{ ...item, quantity }}
            busy={false}
          />
        </DataProvider>,
      ),
    );
  const box = () => document.querySelector<HTMLInputElement>("#count-qty")!;
  const figures = () => [...document.querySelectorAll(".sup-figures dd")].map((e) => e.textContent);
  const open10 = async () => {
    await draw(10);
    await press("Count stock");
  };

  it("is followed by a box nobody typed in, so no old number is saved as counted", async () => {
    await open10();
    await draw(7);
    expect(box().value).toBe("7");
    expect(figures()).toEqual(["7", "0"]);
    // Still selected: the count is typed over it, not behind it.
    expect(document.activeElement).toBe(box());
    expect([box().selectionStart, box().selectionEnd]).toEqual([0, 1]);
    await press("Save count");
    expect(counts).toEqual([]);
  });

  it.each(["12", "10"])(
    "leaves the %s that was typed, and says the difference to it",
    async (n) => {
      await open10();
      await count(n);
      await draw(7);
      expect(box().value).toBe(n);
      expect(figures()).toEqual(["7", `+${Number(n) - 7}`]);
      await press("Save count");
      expect(counts).toEqual([{ item: "i1", counted: Number(n) }]);
    },
  );

  it("leaves a box that was emptied", async () => {
    await open10();
    await count("");
    await draw(7);
    expect(box().value).toBe("");
    expect(figures()).toEqual(["7", "–"]);
  });

  it("does not change a count that is being sent", async () => {
    let answer = () => {};
    hold.count = new Promise((done) => (answer = done));
    await open10();
    await count("9");
    await enter();
    await draw(7);
    expect(box().value).toBe("9");
    answer();
    await settle();
    expect(counts).toEqual([{ item: "i1", counted: 9 }]);
  });
});
