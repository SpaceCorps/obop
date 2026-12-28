// @vitest-environment jsdom
// The bank and cash cards of the Accounting home (U071): a journal without any statement line is not
// "all matched", and offers the way to get lines in.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { App } from "../../Chrome.tsx";
import { DataProvider } from "../../data.tsx";
import { AccountingOverview } from "./Overview.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const model = (name: string) => ({
  name,
  description: "",
  fields: [{ name: "name", kind: "text", class: "none", description: "" }],
  actions: [],
  can_create: true,
  can_bulk_create: true,
});
const app: App = {
  id: "accounting",
  name: "Accounting",
  color: "blue",
  module: {
    id: "accounting",
    name: "Accounting",
    models: [model("accounting_move"), model("accounting_bank_statement_line")],
  } as unknown as App["module"],
};

const journals = [
  { id: "j1", kind: "bank", code: "BNK1", name: "Empty bank" },
  { id: "j2", kind: "cash", code: "CSH1", name: "Till" },
  { id: "j3", kind: "bank", code: "BNK2", name: "Matched bank" },
];
const lines = [{ key: { journal_id: "j3", state: "matched" }, count: 2, measures: {} }];

let container: HTMLDivElement;
let root: Root;

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: { body?: string }) => {
      const body = JSON.parse(init?.body ?? "{}");
      if (url.includes("accounting_journal/search"))
        return Response.json({ value: { rows: journals, total: 3, groups: [] }, denied: [] });
      const bank = url.includes("accounting_bank_statement_line/") && body.aggregate;
      return Response.json({ value: { rows: [], total: 0, groups: bank ? lines : [] } });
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
});

const card = (name: string) =>
  [...container.querySelectorAll("article")].find((a) => a.textContent?.includes(name))!;

describe("a bank or cash journal without statement lines", () => {
  it("is not shown as done, and offers an import (bank) or a new entry (cash)", async () => {
    await act(async () => {
      root.render(
        <DataProvider
          token="t"
          modules={[app.module]}
          apps={[app]}
          notify={() => {}}
          confirm={async () => true}
          linkFor={() => null}
        >
          <AccountingOverview app={app} />
        </DataProvider>,
      );
    });
    for (let i = 0; i < 3; i++) await act(async () => new Promise((r) => setTimeout(r, 0)));
    const bank = card("Empty bank");
    expect(bank.querySelector(".acc-done")).toBeNull();
    expect(bank.textContent).toContain("No statement lines yet");
    const button = [...bank.querySelectorAll("button")].find(
      (b) => b.textContent?.trim() === "Import a statement",
    )!;
    expect(button).toBeTruthy();

    const cash = card("Till");
    expect(cash.querySelector(".acc-done")).toBeNull();
    expect(cash.querySelector("a.btn")?.textContent).toContain("New entry");

    const matched = card("Matched bank");
    expect(matched.querySelector(".acc-done")?.textContent).toContain("All matched");

    await act(async () => button.click());
    expect(document.body.querySelector("[role=dialog]")?.textContent).toContain("CSV");
  });
});
