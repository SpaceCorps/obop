// @vitest-environment jsdom
// Match transactions: the count and the sum are of everything left to match, not of the rows that
// were loaded, and the lines on the bank account, which are no open items, are still offered.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

type Body = { filter?: { field: string; op: string; value: unknown }[] };
const asked: { model: string; filter: Body["filter"] }[] = [];

vi.mock("../../api.ts", async (original) => ({
  ...(await original<object>()),
  search: async (_token: string, model: string, body: Body) => {
    asked.push({ model, filter: body.filter });
    if (model === "accounting_journal")
      return {
        rows: [{ id: "j", kind: "bank", name: "Bank", default_account_id: "1940", active: true }],
        total: 1,
        denied: [],
      };
    if (model === "accounting_account")
      return {
        rows: [
          { id: "1510", code: "1510", account_type: "asset_receivable" },
          { id: "1940", code: "1940", account_type: "asset_cash" },
        ],
        total: 2,
        denied: [],
      };
    if (model === "accounting_bank_statement_line")
      return {
        rows: [
          { id: "l1", journal_id: "j", amount: 10_000, label: "A", date: "2026-09-01" },
          { id: "l2", journal_id: "j", amount: 10_000, label: "B", date: "2026-09-02" },
        ],
        total: 812,
        denied: [],
      };
    return { rows: [], total: 0, denied: [] };
  },
  aggregate: async () => ({
    groups: [{ key: {}, count: 812, measures: { "sum:amount": 8_120_000 } }],
    total: 812,
    denied: [],
  }),
  call: async () => ({ kind: "ok", value: { suggestions: [] }, denied: [] }),
}));
vi.mock("../../data.tsx", async (original) => ({
  ...(await original<object>()),
  useData: () => ({ token: "t", notify: () => {}, changed: () => {} }),
}));
vi.mock("../../media.ts", () => ({ useMedia: () => false }));
const { ReconcileView } = await import("./Reconcile.tsx");

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

it("counts and adds up everything left to match, and offers the bank account's lines", async () => {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const props = { app: { id: "accounting" }, route: { section: "" }, go: () => {} };
  await act(async () => root.render(createElement(ReconcileView as never, props as never)));
  for (let i = 0; i < 3; i++) await act(async () => {});
  const text = host.textContent ?? "";
  await act(async () => root.unmount());
  host.remove();

  expect(text).toContain("812 to match · €81,200.00");
  expect(text).toContain("The first 2 are shown.");

  const items = asked.filter((a) => a.model === "accounting_move_line");
  const onAccounts = items.map((a) => ({
    accounts: a.filter?.find((f) => f.field === "account_id")?.value,
    open: a.filter?.some((f) => f.field === "settled") ?? false,
  }));
  expect(onAccounts).toEqual([
    { accounts: ["1510"], open: true },
    { accounts: ["1940"], open: false },
  ]);
});
