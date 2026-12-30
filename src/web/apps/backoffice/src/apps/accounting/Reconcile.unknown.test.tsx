// @vitest-environment jsdom
// Match transactions when a request behind the proposals fails: an entry that may be used already
// is not offered, not even to the Enter key, the person reads why and can try again. The rest of
// the screen keeps working.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { ModuleMeta, Row } from "../../api.ts";
import type { App } from "../../Chrome.tsx";
import { DataProvider } from "../../data.tsx";
import { backoff } from "../../net.ts";
import type { Route } from "../../route.ts";
import { ReconcileView } from "./Reconcile.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
vi.mock("../../media.ts", async (original) => ({
  ...(await original<object>()),
  useMedia: () => false,
}));

const LINE = "accounting_bank_statement_line";
const module: ModuleMeta = { id: "accounting", name: "Accounting", models: [] };
const app = { id: "accounting", name: "Accounting", color: "#000000", module } as App;
const route = { app: "accounting", model: LINE, view: "reconcile", id: "", section: "" } as Route;

type Filter = { field: string; op: string; value: unknown };
type Body = Record<string, unknown> & { filter?: Filter[]; offset?: number; limit?: number };
/** The two requests that say which entries are used: matched to, and paid by, a transaction. */
type Asked = "matched" | "paid";

let tables: Record<string, Row[]>;
let candidates: object[];
/** Which of the two fail, and on which accounts' entries (all of them by default). */
let failing: Asked[];
let failsFor: (ids: string[]) => boolean;
/** An answer that waits until the test lets it go. */
let held: Promise<void> | null;
let sent: string[];
let container: HTMLDivElement;
let root: Root;

const item = (id: string, account: string, more: object = {}) =>
  ({
    id,
    label: id,
    account_id: account,
    move_id: `entry ${id}`,
    debit: 10_000,
    credit: 0,
    entry_state: "posted",
    settled: false,
    ...more,
  }) as Row;
const transaction = (id: string, more: object = {}) =>
  ({
    id,
    journal_id: "bank",
    date: "2026-09-01",
    label: id,
    amount: 10_000,
    state: "unmatched",
    move_line_id: null,
    settles_line_id: null,
    ...more,
  }) as Row;

const broken = () => Response.json({ error: "The server had a problem" }, { status: 500 });
const answer = (value: unknown) => Response.json({ value, denied: [] });
const holds = (row: Row, f: Filter) =>
  f.op === "in" ? (f.value as unknown[]).includes(row[f.field]) : row[f.field] === f.value;

async function server(path: string, body: Body): Promise<Response> {
  const [, model = "", command = ""] = /\/api\/(\w+)\/(\w+)/.exec(path) ?? [];
  if (model === "bank_matching" && command === "suggest")
    return answer({ suggestions: [{ candidates }] });
  if (command === "get") return answer({ booked: false });
  if (command !== "search") {
    sent.push(`${model}.${command} ${JSON.stringify(body)}`);
    const row = tables[model]?.find((r) => r.id === body.id);
    if (command === "match") Object.assign(row!, { state: "matched" });
    if (command === "update") Object.assign(row!, body);
    return answer(row ?? { move_id: "entry booked" });
  }
  if (body.aggregate) return answer({ groups: [], total: 0 });
  const used = body.filter?.find((f) => f.op === "in" && f.field.endsWith("_line_id"));
  if (model === LINE && used) {
    const asked: Asked = used.field === "move_line_id" ? "matched" : "paid";
    if (held) await held;
    if (failing.includes(asked) && failsFor(used.value as string[])) return broken();
  }
  const rows = (tables[model] ?? []).filter((r) => (body.filter ?? []).every((f) => holds(r, f)));
  const from = body.offset ?? 0;
  return answer({ rows: rows.slice(from, from + (body.limit ?? 50)), total: rows.length });
}

const wait = (ms: number) => act(async () => new Promise<void>((done) => setTimeout(done, ms)));
const settle = async () => {
  for (let i = 0; i < 8; i++) await wait(0);
};
const until = async (ready: () => boolean) => {
  for (let i = 0; i < 1500 && !ready(); i++) await wait(10);
  expect(ready()).toBe(true);
};

const part = () => document.querySelector<HTMLElement>(".acc-rec-props")!;
const alert = () => part().querySelector('[role="alert"]');
const waiting = () => !part() || !!part().querySelector(".skel");
const offered = () => [...part().querySelectorAll(".acc-prop strong")].map((e) => e.textContent);
const button = (name: string, within: ParentNode = document) =>
  [...within.querySelectorAll("button")].find((b) => b.textContent?.trim() === name);
const click = async (el: HTMLElement) => {
  await act(async () => {
    el.focus();
    el.click();
  });
  await settle();
};
const press = async (key: string) => {
  await act(async () => {
    (document.activeElement ?? document.body).dispatchEvent(
      new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }),
    );
  });
  await settle();
};
const title = () => document.querySelector(".acc-rec-title")?.textContent;

async function open() {
  await act(async () =>
    root.render(
      <DataProvider
        token="t"
        modules={[module]}
        apps={[app]}
        notify={() => {}}
        confirm={async () => true}
        linkFor={() => null}
      >
        <ReconcileView app={app} model={{ name: LINE } as never} route={route} go={() => {}} />
      </DataProvider>,
    ),
  );
  await until(() => !waiting());
}

const FREE = "entry free · free";
const OPEN = "entry open · open";

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  localStorage.clear();
  backoff.delays = [0, 0];
  failing = [];
  failsFor = () => true;
  held = null;
  sent = [];
  candidates = [];
  const items = [
    item("used", "1940"),
    item("free", "1940"),
    // Paid after the open items were read, so the server still gives it as open.
    item("paid", "1510"),
    item("open", "1510"),
  ];
  tables = {
    accounting_journal: [
      { id: "bank", name: "Bank", kind: "bank", active: true, default_account_id: "1940" } as Row,
    ],
    accounting_account: [
      { id: "1510", code: "1510", name: "Receivables", account_type: "asset_receivable" } as Row,
      { id: "1940", code: "1940", name: "Bank account", account_type: "asset_cash" } as Row,
      { id: "4970", code: "4970", name: "Bank charges", account_type: "expense" } as Row,
    ],
    accounting_move_line: items,
    accounting_move: items.map(
      (i) => ({ id: i.move_id, state: "posted", journal_id: "bank", reference: i.move_id }) as Row,
    ),
    [LINE]: [
      transaction("first"),
      transaction("second"),
      transaction("done", { state: "matched", move_line_id: "used" }),
      transaction("payer", { state: "matched", settles_line_id: "paid" }),
    ],
  };
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) =>
      server(String(url), JSON.parse(String(init?.body ?? "{}")) as Body),
    ),
  );
  container = document.body.appendChild(document.createElement("div"));
  root = createRoot(container);
});
afterEach(async () => {
  await act(async () => root.unmount());
  document.body.replaceChildren();
  vi.unstubAllGlobals();
});

describe("when it is known which entries are used", () => {
  it("offers the others, and Enter matches the first", async () => {
    await open();
    expect(offered()).toEqual([FREE, OPEN]);
    expect(alert()).toBeNull();
    await press("Enter");
    expect(sent).toEqual([
      `${LINE}.update {"id":"first","move_line_id":"free"}`,
      `${LINE}.match {"id":"first"}`,
    ]);
    // The next transaction is not offered the entry that was just matched.
    await until(() => title() === "second" && !waiting());
    expect(offered()).toEqual([OPEN]);
  });

  it("still says so when nothing has the amount", async () => {
    tables.accounting_move_line = [];
    await open();
    expect(part().textContent).toContain("No open item has this amount.");
    expect(alert()).toBeNull();
  });
});

describe("when it is not known which entries are used", () => {
  const nothingOffered = async () => {
    expect(offered()).toEqual([]);
    expect(alert()?.textContent).toContain("Could not load records");
    expect(alert()?.textContent).toContain("The server had a problem");
    expect(part().textContent).not.toContain("No open item has this amount");
    // Enter takes the first proposal, so it must not find one either.
    await press("Enter");
    expect(sent).toEqual([]);
  };

  it.each<[string, Asked[]]>([
    ["the matched ones", ["matched"]],
    ["the paid ones", ["paid"]],
    ["both", ["matched", "paid"]],
  ])("offers nothing when the request for %s fails", async (_, which) => {
    failing = which;
    await open();
    await nothingOffered();
  });

  it.each<[string, string]>([
    ["the bank account", "used"],
    ["the open items", "paid"],
  ])("offers nothing when it fails for %s only", async (_, id) => {
    failing = ["matched", "paid"];
    failsFor = (ids) => ids.includes(id);
    await open();
    await nothingOffered();
  });

  it("offers nothing when it fails for a later page", async () => {
    // The first 50 are all used, so a second page is read.
    const many = Array.from({ length: 50 }, (_, i) => item(`old${i}`, "1940"));
    tables.accounting_move_line!.unshift(...many);
    tables[LINE]!.push(
      ...many.map((i) => transaction(`by ${i.id}`, { state: "matched", move_line_id: i.id })),
    );
    failing = ["matched"];
    failsFor = (ids) => ids.includes("used");
    await open();
    await nothingOffered();
  });

  it("does not offer an invoice then either", async () => {
    // Its payment may be one of the entries on the bank account that could not be checked.
    candidates = [{ invoice_id: "i1", number: "2026-7", basis: "move", account_id: "1510" }];
    await open();
    expect(offered()).toContain("Invoice 2026-7");
    failing = ["matched"];
    await press("j");
    await until(() => title() === "second" && !waiting());
    await nothingOffered();
  });

  it("offers nothing to the next transaction when the first load worked", async () => {
    await open();
    expect(offered()).toEqual([FREE, OPEN]);
    failing = ["matched"];
    await press("Enter");
    await until(() => title() === "second" && !waiting());
    sent = [];
    // Without the answer, "free" would be offered again, now that the first one uses it.
    await nothingOffered();
  });
});

describe("after a failure", () => {
  it("tries again, and the focus stays in the proposals", async () => {
    failing = ["matched"];
    await open();
    await click(button("Try again")!);
    await until(() => !waiting());
    expect(alert()).not.toBeNull();
    failing = [];
    let go!: () => void;
    held = new Promise<void>((done) => (go = done));
    await click(button("Try again")!);
    // While it is read again nothing is offered, and the error is gone.
    expect(waiting()).toBe(true);
    expect(alert()).toBeNull();
    expect(document.activeElement?.textContent).toBe("Proposals");
    await press("Enter");
    expect(sent).toEqual([]);
    await act(async () => go());
    await until(() => !waiting());
    expect(offered()).toEqual([FREE, OPEN]);
    expect(alert()).toBeNull();
  });

  it("keeps the list, the other transactions and booking to an account", async () => {
    failing = ["matched"];
    await open();
    expect(document.querySelectorAll(".acc-rec-line")).toHaveLength(2);
    failing = [];
    await press("j");
    await until(() => title() === "second" && !waiting());
    expect(offered()).toEqual([FREE, OPEN]);
    failing = ["matched"];
    await press("k");
    await until(() => title() === "first" && !waiting());
    expect(offered()).toEqual([]);
    const account = document.querySelector<HTMLSelectElement>(".acc-book-form select")!;
    await act(async () => {
      account.value = "4970";
      account.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await click(button("Book and match", document.querySelector(".acc-book-form")!)!);
    expect(sent[0]).toBe('bank_matching.book {"bank_line":"first","counter_account":"4970"}');
  });
});
