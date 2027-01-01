// @vitest-environment jsdom
// The booking settings mounted with a fake `fetch` that keeps them like the server does: a setting
// that is left out stays, an empty text clears one. Only what was changed is sent, so what a
// colleague changed meanwhile stays, and the page shows it after the save.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { ModelMeta } from "../../api.ts";
import { DataProvider } from "../../data.tsx";
import { BookingSettings } from "./BookingSettings.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;
/** The stored settings and records. */
let stored: Record<string, unknown>;
let records: Record<string, Record<string, unknown>[]>;
/** The body of each save, in order. */
let sent: Record<string, unknown>[];
/** What the server refuses the next save with. */
let refusal: string;
const notify = vi.fn();

const answer = (value: unknown) => Response.json({ value, denied: [] });
async function serve(url: unknown, init?: RequestInit): Promise<Response> {
  const [model, command] = String(url).replace("/api/", "").split("?")[0]!.split("/");
  const body = JSON.parse(String(init?.body ?? "{}")) as Record<string, unknown>;
  if (model !== "invoice_posting_setting") {
    const rows = records[model!] ?? [];
    return answer({ rows, total: rows.length });
  }
  if (command === "update") {
    sent.push(body);
    if (refusal) return Response.json({ error: refusal }, { status: 400 });
    Object.assign(stored, body);
  }
  return answer({ ...stored, ready: true, missing: [] });
}

const settle = async () => {
  for (let i = 0; i < 6; i++) await act(async () => vi.advanceTimersByTimeAsync(20));
};
const select = (label: string) =>
  [...host.querySelectorAll("select")].find((s) => s.labels[0]?.textContent?.startsWith(label))!;
const shown = (label: string) => select(label).selectedOptions[0]?.textContent;
const bookOnPost = () => host.querySelector<HTMLInputElement>("input[type=checkbox]")!;
const save = () =>
  [...host.querySelectorAll("button")].find((b) => b.textContent?.trim() === "Save")!;
const choose = (label: string, value: string) =>
  act(async () => {
    select(label).value = value;
    select(label).dispatchEvent(new Event("change", { bubbles: true }));
  });
const press = async (el: HTMLElement) => {
  await act(async () => el.click());
  await settle();
};

beforeEach(async () => {
  vi.useFakeTimers();
  provideCatalogue("en", {});
  await setLanguage("en", false);
  stored = {
    book_on_post: false,
    journal: "j1",
    receivable_account: "a1",
    revenue_account: "r1",
    tax: "t1",
    vat_account: "v1",
  };
  records = {
    accounting_journal: [{ id: "j1", code: "S", name: "Sales", kind: "sale" }],
    accounting_account: [
      { id: "a1", code: "1510", name: "Receivables", account_type: "asset_receivable" },
      { id: "r1", code: "3001", name: "Goods", account_type: "income" },
      { id: "r2", code: "3002", name: "Services", account_type: "income" },
      { id: "v1", code: "2611", name: "VAT", account_type: "liability_current" },
    ],
    accounting_tax: [
      { id: "t1", name: "25 %", scope: "sales" },
      { id: "t2", name: "12 %", scope: "sales" },
    ],
  };
  sent = [];
  refusal = "";
  notify.mockClear();
  vi.stubGlobal("fetch", vi.fn(serve));
  const text = (name: string) => ({ name, kind: "text", required: true });
  const models = Object.keys(records).map((name) => ({
    name,
    can_create: true,
    actions: [],
    fields: name === "accounting_tax" ? [text("name")] : [text("code"), text("name")],
  }));
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
  await act(async () =>
    root.render(
      <DataProvider
        token="t"
        modules={[{ id: "a", name: "A", models: models as unknown as ModelMeta[] }]}
        apps={[]}
        notify={notify}
        confirm={async () => true}
        linkFor={() => null}
      >
        <BookingSettings />
      </DataProvider>,
    ),
  );
  await settle();
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

it("sends only what was changed, and shows what a colleague changed meanwhile", async () => {
  expect(save().disabled).toBe(true);
  stored.revenue_account = "r2";
  await press(bookOnPost());
  await press(save());
  expect(sent).toEqual([{ book_on_post: true }]);
  expect(stored.revenue_account).toBe("r2");
  expect(shown("Revenue account")).toBe("3002 · Services");
  expect(save().disabled).toBe(true);
  // The next save starts from what the server answered.
  await choose("Tax", "t2");
  await press(save());
  expect(sent[1]).toEqual({ tax: "t2" });
});

it("sends a setting that was cleared", async () => {
  await choose("VAT account", "");
  await press(save());
  expect(sent).toEqual([{ vat_account: "" }]);
  expect(shown("VAT account")).toBe("The tax's own account");
});

it("names an account that was made after the page was opened", async () => {
  records.accounting_account!.push({
    id: "r3",
    code: "3003",
    name: "Rent",
    account_type: "income",
  });
  stored.revenue_account = "r3";
  await press(bookOnPost());
  await press(save());
  expect(shown("Revenue account")).toMatch(/3003.*Rent/);
});

it("keeps what was chosen when the server refuses it, and sends it again", async () => {
  refusal = "the tax is not a sales tax";
  await choose("Tax", "t2");
  await press(save());
  expect(notify).toHaveBeenCalledWith(expect.stringContaining("sales tax"), "error");
  expect(shown("Tax")).toBe("12 %");
  refusal = "";
  await press(save());
  expect(sent).toEqual([{ tax: "t2" }, { tax: "t2" }]);
});
