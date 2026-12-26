// @vitest-environment jsdom
// A pivot of amounts in several currencies: the company's one comes first and each can be shown
// alone, a long row name is cut with the whole of it in its title, and only the label of the rows
// sticks to the left edge, never a currency under it.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setInstanceDefaults, setLanguage } from "@obop/ui";
import type { FieldMeta, ModelMeta, ModuleMeta } from "../api.ts";
import { DataProvider } from "../data.tsx";
import { emptyState } from "../query.ts";
import { PivotView } from "./PivotView.tsx";
import type { ViewProps } from "./types.ts";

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
const model: ModelMeta = {
  name: "claim",
  description: "",
  can_create: true,
  can_update: true,
  can_delete: false,
  fields: [
    field("title", { required: true }),
    field("stage", { kind: "select", required: true, options: ["new", "old"] }),
    field("currency"),
    field("amount", { kind: "money" }),
  ],
  actions: [],
};
const modules: ModuleMeta[] = [{ id: "expenses", name: "Expenses", models: [model] }];

let container: HTMLDivElement;
let root: Root;

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  await setInstanceDefaults({ currency: "SEK" });
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => new Response(JSON.stringify({ value: { rows: [], total: 0 } }))),
  );
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});
afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
  await setInstanceDefaults({ currency: "EUR" });
});

async function mount() {
  const rows = [
    { id: "a", title: "x", stage: "new", currency: "EUR", amount: 500 },
    { id: "b", title: "y", stage: "old", currency: "SEK", amount: 100 },
  ];
  const props = {
    model,
    title: "Claim",
    fields: model.fields,
    rows,
    state: { ...emptyState(), pivot: { row: "stage", col: "", measure: "amount" } },
    setState: () => {},
    drill: () => {},
  } as unknown as ViewProps;
  await act(async () => {
    root.render(
      <DataProvider
        token="t"
        modules={modules}
        apps={[]}
        notify={() => {}}
        confirm={async () => true}
        linkFor={() => null}
      >
        <PivotView {...props} />
      </DataProvider>,
    );
  });
}

const heads = () =>
  [...container.querySelectorAll<HTMLElement>("thead th")].map((th) => th.textContent ?? "");
const button = (name: string) =>
  [...container.querySelectorAll<HTMLButtonElement>(".switcher button")].find(
    (b) => b.textContent === name,
  )!;

describe("a pivot in several currencies", () => {
  it("shows the company's first and one alone when picked", async () => {
    await mount();
    expect(container.textContent).toContain("2 currencies");
    expect(heads().slice(-2)).toEqual(["SEK", "EUR"]);
    await act(async () => button("EUR").click());
    expect(heads()).not.toContain("SEK");
    expect(button("EUR").getAttribute("aria-pressed")).toBe("true");
    await act(async () => button("All").click());
    expect(heads().slice(-2)).toEqual(["SEK", "EUR"]);
  });

  it("titles its row names and sticks only the label of the rows", async () => {
    await mount();
    const name = container.querySelector<HTMLButtonElement>("tbody th .cellbtn")!;
    expect(name.title).toBe(name.textContent);
    const css = readFileSync(join(import.meta.dirname, "../charts.css"), "utf8");
    const sticky = /([^{}]+)\{[^{}]*position: sticky/.exec(css)![1]!.trim();
    const first = [...container.querySelectorAll("thead tr > th:first-child")];
    expect(first.map((th) => th.matches(sticky))).toEqual([true, false]);
  });
});
