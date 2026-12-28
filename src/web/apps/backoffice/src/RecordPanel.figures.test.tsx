// @vitest-environment jsdom
// The amounts of a record's header. A phone has room for one unnamed amount beside the state; with
// several, each is named, so a received total of 0 is never read as the order's total. The model's
// card sum leads, wherever it stands in the list.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setInstanceDefaults, setLanguage } from "@obop/ui";
import type { FieldMeta, ModelMeta, ModuleMeta, Row } from "./api.ts";
import { DataProvider } from "./data.tsx";
import { RecordPanel } from "./RecordPanel.tsx";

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
const order: ModelMeta = {
  name: "order",
  description: "",
  can_create: true,
  can_update: true,
  can_delete: false,
  fields: [
    field("number"),
    field("total", { kind: "money", computed: true }),
    field("received_total", { kind: "money", computed: true }),
  ],
  actions: [],
  ui: { card_sum: "total" },
};

let container: HTMLDivElement;
let root: Root;

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  await setInstanceDefaults({ currency: "EUR" });
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => new Response(JSON.stringify({ value: { rows: [], total: 0 } }))),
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

const phone = () =>
  vi.stubGlobal("matchMedia", (query: string) => ({
    matches: query === "(max-width: 40rem)",
    addEventListener: () => {},
    removeEventListener: () => {},
  }));

async function open(row: Row) {
  const modules: ModuleMeta[] = [{ id: "m", name: "M", models: [order] }];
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
        <RecordPanel
          model={order}
          fields={order.fields}
          row={row}
          defaults={{}}
          withheld={[]}
          title="PO-1"
          onClose={() => {}}
          onSaved={() => {}}
        />
      </DataProvider>,
    );
  });
  await act(async () => new Promise((done) => setTimeout(done, 0)));
}

const figures = () =>
  [...container.querySelectorAll(".rec-figure")].map((x) => [
    x.querySelector("dt")!.textContent,
    x.querySelector("dd")!.textContent,
  ]);
const headline = () => container.querySelector(".rec-figure.headline dt")?.textContent;

const row = { id: "o1", number: "PO-1", total: 125000, received_total: 0 };

describe("the amounts in a record's header", () => {
  it("are all named on a phone when there are several", async () => {
    phone();
    await open(row);
    expect(figures()).toEqual([
      ["Total", "€1,250.00"],
      ["Received total", "€0.00"],
    ]);
    expect(container.querySelector(".rec-strip .amount")).toBeNull();
    expect(headline()).toBe("Total");
  });

  it("is the one amount beside the state on a phone when there is only one", async () => {
    phone();
    await open({ id: "o1", number: "PO-1", total: 125000 });
    expect(container.querySelector(".rec-strip .amount")?.textContent).toBe("€1,250.00");
    expect(figures()).toEqual([]);
  });

  it("lead with the card sum, not the last figure", async () => {
    await open(row);
    expect(figures()).toHaveLength(2);
    expect(headline()).toBe("Total");
  });
});
