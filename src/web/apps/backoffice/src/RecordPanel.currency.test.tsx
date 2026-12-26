// @vitest-environment jsdom
// The amounts of a record are read in the currency the form holds, not the one it opened with:
// yen has no decimals and the dinar three, and money is stored in the smallest unit of each.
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
const claim: ModelMeta = {
  name: "claim",
  description: "",
  can_create: true,
  can_update: true,
  can_delete: false,
  fields: [
    field("title", { required: true }),
    field("currency"),
    field("amount", { kind: "money", required: true }),
  ],
  actions: [],
};
const modules: ModuleMeta[] = [{ id: "expenses", name: "Expenses", models: [claim] }];

let container: HTMLDivElement;
let root: Root;
let sent: { url: string; body: Record<string, unknown> }[];

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  await setInstanceDefaults({ currency: "SEK" });
  sent = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      const path = String(url).replace(/\?.*$/, "");
      if (path.endsWith("/claim/create") || path.endsWith("/claim/update"))
        sent.push({ url: path, body: JSON.parse(String(init?.body)) });
      return new Response(JSON.stringify({ value: { id: "c1", rows: [], total: 0 } }));
    }),
  );
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});
afterEach(async () => {
  act(() => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
  await setInstanceDefaults({ currency: "EUR" });
});

async function open(row: Row | null) {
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
          model={claim}
          fields={claim.fields}
          row={row}
          defaults={{}}
          withheld={[]}
          title="Claim"
          onClose={() => {}}
          onSaved={() => {}}
        />
      </DataProvider>,
    );
  });
}

const boxes = () => [...container.querySelectorAll<HTMLInputElement>("form input")];
const titleBox = () => boxes()[0]!;
const amountBox = () => container.querySelector<HTMLInputElement>('input[inputmode="decimal"]')!;
const type = (el: HTMLInputElement, v: string) =>
  act(async () => {
    const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    set.call(el, v);
    el.dispatchEvent(new Event("input", { bubbles: true }));
  });
const currency = (code: string) =>
  act(async () => {
    const select = container.querySelector<HTMLSelectElement>("select.currencyselect")!;
    const set = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value")!.set!;
    set.call(select, code);
    select.dispatchEvent(new Event("change", { bubbles: true }));
  });
const submit = () =>
  act(async () => {
    container.querySelector<HTMLButtonElement>('button[type="submit"]')!.click();
  });

describe("a new record in another currency than the instance's", () => {
  it("reads an amount typed before the currency was chosen in that currency", async () => {
    await open(null);
    await type(titleBox(), "Taxi Narita");
    await type(amountBox(), "5000");
    await currency("JPY");
    await submit();
    expect(sent).toEqual([
      {
        url: "/api/claim/create",
        body: { title: "Taxi Narita", currency: "JPY", amount: 5000 },
      },
    ]);
  });

  it("reads three decimals for a dinar", async () => {
    await open(null);
    await type(titleBox(), "Fee");
    await currency("KWD");
    await type(amountBox(), "5.5");
    await submit();
    expect(sent[0]!.body).toEqual({ title: "Fee", currency: "KWD", amount: 5500 });
  });
});

describe("a saved record whose currency is changed", () => {
  const saved = (amount: number): Row => ({ id: "c1", title: "Hotel", currency: "SEK", amount });

  it("sends the same amount in the new currency's units", async () => {
    await open(saved(5000));
    await currency("JPY");
    expect(amountBox().value).toBe("50");
    await submit();
    expect(sent).toEqual([
      { url: "/api/claim/update", body: { id: "c1", currency: "JPY", amount: 50 } },
    ]);
  });

  it("leaves the amount alone when the new currency has the same decimals", async () => {
    await open(saved(5000));
    await currency("EUR");
    await submit();
    expect(sent).toEqual([{ url: "/api/claim/update", body: { id: "c1", currency: "EUR" } }]);
  });

  it("does not save an amount the new currency cannot hold", async () => {
    await open(saved(5050));
    await currency("JPY");
    await submit();
    expect(sent).toEqual([]);
    expect(container.textContent).toContain("Amount must be an amount like");
  });
});
