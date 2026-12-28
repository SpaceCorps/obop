// @vitest-environment jsdom
// The search box's two boxes and the view buttons: the suggestions and the filter panel are never
// open together (U144), and the view buttons can give up their words on a narrow panel (U215).
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { FieldMeta } from "./api.ts";
import { ControlPanel } from "./ControlPanel.tsx";
import { DataProvider } from "./data.tsx";
import type { ViewState } from "./query.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const fields: FieldMeta[] = [
  {
    name: "name",
    kind: "text",
    description: "",
    class: "none",
    personal_data: false,
    required: true,
  },
];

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
afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
});

function Panel({ start = { facets: [], group: [] } }: { start?: ViewState }) {
  const [state, setState] = useState<ViewState>(start);
  return (
    <ControlPanel
      appName="Contacts"
      title="Partner"
      model="partner"
      fields={fields}
      canCreate
      onNew={() => {}}
      state={state}
      setState={setState}
      lookup={{ label: () => "", search: () => [] } as never}
      views={[
        { id: "list", label: "List", icon: "list" },
        { id: "kanban", label: "Board", icon: "columns" },
      ]}
      view="kanban"
      setView={() => {}}
      applyFavorite={() => {}}
      count={3}
    />
  );
}

const render = (start?: ViewState) =>
  act(async () =>
    root.render(
      <DataProvider
        token="t"
        modules={[]}
        apps={[]}
        notify={() => {}}
        confirm={async () => true}
        linkFor={() => null}
      >
        <Panel start={start} />
      </DataProvider>,
    ),
  );
const input = () => container.querySelector<HTMLInputElement>('input[role="combobox"]')!;
const type = (value: string) =>
  act(async () => {
    const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    set.call(input(), value);
    input().dispatchEvent(new Event("input", { bubbles: true }));
  });
const funnel = () => container.querySelector<HTMLButtonElement>("button.caretbtn")!;
const suggestions = () => !!container.querySelector('[role="listbox"]');
const panel = () => !!container.querySelector(".fp-wrap");

describe("the search box", () => {
  it("closes the suggestions when the filter panel opens, and the panel when typing", async () => {
    await render();
    await type("cha");
    expect([suggestions(), panel()]).toEqual([true, false]);
    await act(async () => funnel().click());
    expect([suggestions(), panel()]).toEqual([false, true]);
    await type("chai");
    expect([suggestions(), panel()]).toEqual([true, false]);
  });

  it("keeps one box open with the keys too", async () => {
    await render();
    await type("cha");
    const down = (altKey: boolean) =>
      act(async () => {
        input().dispatchEvent(
          new KeyboardEvent("keydown", { key: "ArrowDown", altKey, bubbles: true }),
        );
      });
    await down(true);
    expect([suggestions(), panel()]).toEqual([false, true]);
    await down(false);
    expect([suggestions(), panel()]).toEqual([true, false]);
  });

  // Only the chips and the input wrap (a layout cannot be measured here): the search icon and the
  // buttons stay beside them, so one long chip never makes the box three rows high.
  it("keeps the icon and the buttons out of the row the chips and the input wrap in", async () => {
    await render({ facets: [{ op: "contains", f: "name", v: "chai" }], group: [] });
    const box = container.querySelector(".searchbox")!;
    const body = box.querySelector(":scope > .searchbox-body")!;
    expect([...box.children].map((e) => e.tagName)).toEqual(["svg", "DIV", "BUTTON"]);
    expect([...body.children].map((e) => e.tagName)).toEqual(["UL", "INPUT"]);
    const chip = body.querySelector(".facet > span")!;
    expect(chip.getAttribute("title")).toBe(chip.textContent);
  });
});

describe("the view buttons", () => {
  it("keep their names when their words are hidden", async () => {
    await render();
    const views = [
      ...container.querySelectorAll<HTMLButtonElement>(".cp-bottom > .switcher button"),
    ];
    expect(views.map((b) => b.getAttribute("aria-label"))).toEqual(["List", "Board"]);
    expect(views.map((b) => !!b.querySelector(".vlabel"))).toEqual([true, true]);
  });
});
