// @vitest-environment jsdom
// The quick form of a board column reads an amount in the currency chosen in it: 5000 yen is 5000,
// not 5000 kronor in öre (ISO 4217).
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setInstanceDefaults, setLanguage } from "@obop/ui";
import type { FieldMeta, ModelMeta, ModuleMeta } from "../api.ts";
import { DataProvider } from "../data.tsx";
import { emptyState } from "../query.ts";
import { KanbanView } from "./KanbanView.tsx";
import type { ViewProps } from "./types.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
// The board scrolls a column into view; jsdom has no layout to scroll.
Element.prototype.scrollIntoView ??= () => {};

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
  ui: { quick_create: ["title", "currency", "amount"] },
};
const modules: ModuleMeta[] = [{ id: "expenses", name: "Expenses", models: [model] }];

let container: HTMLDivElement;
let root: Root;
let created: Record<string, unknown>[];

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  await setInstanceDefaults({ currency: "SEK" });
  localStorage.clear();
  created = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      if (String(url).replace(/\?.*$/, "").endsWith("/claim/create"))
        created.push(JSON.parse(String(init?.body)));
      return new Response(JSON.stringify({ value: { id: "n1", rows: [], total: 0 } }));
    }),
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

const set = (el: HTMLElement, proto: object, value: string, event: string) =>
  act(async () => {
    Object.getOwnPropertyDescriptor(proto, "value")!.set!.call(el, value);
    el.dispatchEvent(new Event(event, { bubbles: true }));
  });

describe("a board's quick form", () => {
  it("reads the amount in the currency chosen in the form", async () => {
    const rows = [{ id: "a", title: "x", stage: "new", currency: "SEK", amount: 100 }];
    const props: ViewProps = {
      model,
      title: "Claim",
      fields: model.fields,
      rows,
      state: { ...emptyState(), group: ["stage"] },
      setState: () => {},
      selectedId: "",
      onOpen: () => {},
      canCreate: true,
      canUpdate: true,
      update: async () => null,
      create: async () => null,
      moveState: async () => null,
      total: rows.length,
      fetchAll: async () => ({ rows: [], total: 0, complete: true }) as never,
      canDelete: false,
      setDialog: () => {},
      newWith: () => {},
      drill: () => {},
    };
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
          <KanbanView {...props} />
        </DataProvider>,
      );
    });
    const add = container.querySelector<HTMLButtonElement>(
      'button[aria-label="Add a card to New"]',
    )!;
    await act(async () => add.click());
    const form = container.querySelector<HTMLFormElement>("form.quick")!;
    const title = form.querySelector<HTMLInputElement>("input:not([inputmode])")!;
    await set(title, HTMLInputElement.prototype, "Taxi", "input");
    const currency = form.querySelector<HTMLSelectElement>("select")!;
    await set(currency, HTMLSelectElement.prototype, "JPY", "change");
    const amount = form.querySelector<HTMLInputElement>('input[inputmode="decimal"]')!;
    await set(amount, HTMLInputElement.prototype, "5000", "input");
    await act(async () => form.querySelector<HTMLButtonElement>('button[type="submit"]')!.click());
    expect(created).toEqual([{ stage: "new", title: "Taxi", currency: "JPY", amount: 5000 }]);
  });
});

describe("the sum at the head of a column", () => {
  it("shows the company's currency and folds the others behind a button", async () => {
    const rows = [
      { id: "a", title: "x", stage: "new", currency: "EUR", amount: 500 },
      { id: "b", title: "y", stage: "new", currency: "EUR", amount: 500 },
      { id: "c", title: "z", stage: "new", currency: "NOK", amount: 200 },
      { id: "d", title: "w", stage: "new", currency: "SEK", amount: 100 },
    ];
    const props: ViewProps = {
      model,
      title: "Claim",
      fields: model.fields,
      rows,
      state: { ...emptyState(), group: ["stage"] },
      setState: () => {},
      selectedId: "",
      onOpen: () => {},
      canCreate: false,
      canUpdate: false,
      update: async () => null,
      create: async () => null,
      moveState: async () => null,
      total: rows.length,
      fetchAll: async () => ({ rows: [], total: 0, complete: true }) as never,
      canDelete: false,
      setDialog: () => {},
      newWith: () => {},
      drill: () => {},
    };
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
          <KanbanView {...props} />
        </DataProvider>,
      );
    });
    const sum = container.querySelector<HTMLElement>(".kcol .sum")!;
    const shown = () =>
      [...sum.querySelectorAll<HTMLElement>(".sums > span:not(.sr-only)")].map((s) =>
        s.textContent!.replace(/\u00a0/g, " "),
      );
    expect(shown()).toEqual(["SEK 1.00"]);
    expect(sum.textContent).toContain("€10.00");
    const more = sum.querySelector<HTMLButtonElement>("button")!;
    expect(more.textContent).toBe("+2 more currencies");
    await act(async () => more.click());
    expect(shown()).toEqual(["SEK 1.00", "€10.00", "NOK 2.00"]);
    expect(more.getAttribute("aria-expanded")).toBe("true");
  });
});
