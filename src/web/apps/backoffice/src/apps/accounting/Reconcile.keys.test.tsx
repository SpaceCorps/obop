// @vitest-environment jsdom
// Match transactions, the keys: Enter takes the first proposal, which writes to the books, so it
// counts only when it was pressed on the screen and on nothing that Enter works itself. A link, a
// field, a menu, a dialog or a held key keeps it.
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { Dialog, Menu, Popover, provideCatalogue, setLanguage } from "@obop/ui";
import type { ModuleMeta, Row } from "../../api.ts";
import type { App } from "../../Chrome.tsx";
import { DataProvider } from "../../data.tsx";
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

let sent: string[];
let container: HTMLDivElement;
let root: Root;

const transaction = (id: string) =>
  ({
    id,
    journal_id: "bank",
    date: "2026-09-01",
    label: id,
    amount: 10_000,
    state: "unmatched",
  }) as Row;
// One entry on the bank account, so the first proposal of a transaction is "Match".
const tables: Record<string, Row[]> = {
  accounting_journal: [
    { id: "bank", name: "Bank", kind: "bank", active: true, default_account_id: "1940" } as Row,
  ],
  accounting_account: [
    { id: "1940", code: "1940", name: "Bank account", account_type: "asset_cash" } as Row,
  ],
  accounting_move_line: [
    { id: "paid in", account_id: "1940", move_id: "entry", debit: 10_000, credit: 0 } as Row,
  ],
  accounting_move: [{ id: "entry", state: "posted", journal_id: "bank" } as Row],
  [LINE]: [transaction("first"), transaction("second")],
};

async function server(url: string, body: Record<string, unknown>): Promise<Response> {
  const [, model = "", command = ""] = /\/api\/(\w+)\/(\w+)/.exec(url) ?? [];
  const answer = (value: unknown) => Response.json({ value, denied: [] });
  if (command === "suggest") return answer({ suggestions: [] });
  if (command === "get") return answer({ booked: false });
  if (command !== "search") {
    sent.push(`${model}.${command}`);
    return answer({});
  }
  if (body.aggregate) return answer({ groups: [], total: 0 });
  // No transaction uses the entry yet.
  const used = JSON.stringify(body.filter ?? []).includes("_line_id");
  const rows = used || (body.offset ?? 0) ? [] : (tables[model] ?? []);
  return answer({ rows, total: rows.length });
}

const wait = (ms: number) => act(async () => new Promise<void>((done) => setTimeout(done, ms)));
const settle = async () => {
  for (let i = 0; i < 8; i++) await wait(0);
};
const until = async (ready: () => boolean) => {
  for (let i = 0; i < 1500 && !ready(); i++) await wait(10);
  expect(ready()).toBe(true);
};

const find = <T extends HTMLElement = HTMLElement>(selector: string) =>
  document.querySelector<T>(selector)!;
const title = () => document.querySelector(".acc-rec-title")?.textContent;
const MATCHED = [`${LINE}.update`, `${LINE}.match`];

/** A key pressed where the focus is, and whether the screen took it from the browser. */
async function press(key: string, more: KeyboardEventInit = {}) {
  let left = true;
  await act(async () => {
    left = (document.activeElement ?? document.body).dispatchEvent(
      new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...more }),
    );
  });
  await settle();
  return { taken: !left };
}
const focus = (el: HTMLElement) =>
  act(async () => {
    el.focus();
    expect(document.activeElement).toBe(el);
  });

/** An element somewhere else on the page: the sidebar, the top bar, a toast or a menu. */
function elsewhere(html: string) {
  const box = document.body.appendChild(document.createElement("div"));
  box.innerHTML = html;
  return box.firstElementChild as HTMLElement;
}
/** The same, put on the screen. */
function onScreen(html: string) {
  const el = elsewhere(html);
  find(".acc-rec-card").append(el);
  return el;
}
/** Something of the app drawn beside the screen, until the function it returns is called. */
async function beside(node: ReactNode) {
  const side = createRoot(document.body.appendChild(document.createElement("div")));
  await act(async () => side.render(node));
  return () => act(async () => side.unmount());
}
const blur = () => act(async () => (document.activeElement as HTMLElement).blur());

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  localStorage.clear();
  sent = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) =>
      server(String(url), JSON.parse(String(init?.body ?? "{}")) as Record<string, unknown>),
    ),
  );
  // Around the screen, an ancestor that can hold the focus.
  container = document.body.appendChild(document.createElement("div"));
  container.tabIndex = -1;
  root = createRoot(container);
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
  await until(() => !!document.querySelector(".acc-prop"));
});
afterEach(async () => {
  await act(async () => root.unmount());
  document.body.replaceChildren();
  vi.unstubAllGlobals();
});

describe("Enter takes the first proposal", () => {
  it.each<[string, () => HTMLElement]>([
    ["nothing is focused", () => document.body],
    ["the focus is on an ancestor of the screen", () => container],
    ["the focus is on a heading of the screen", () => find("#acc-rec-props-h")],
  ])("when %s", async (_, where) => {
    await focus(where());
    expect((await press("Enter")).taken).toBe(true);
    await until(() => sent.length === 2);
    expect(sent).toEqual(MATCHED);
  });
});

describe("Enter stays with what it was pressed on", () => {
  it.each<[string, () => HTMLElement]>([
    ["the link back to the bank transactions", () => find(".crumbs a")],
    ["a link elsewhere on the page", () => elsewhere(`<a href="#/accounting">Overview</a>`)],
    ["an entry of a menu", () => elsewhere(`<div role="menuitem" tabindex="-1">Sign out</div>`)],
    ["a part of a panel beside the screen", () => elsewhere(`<div tabindex="0">Assistant</div>`)],
    ["a button of the screen", () => find(".acc-rec-line")],
    ["the account to book to", () => find(".acc-book-form select")],
    ["a summary on the screen", () => onScreen(`<summary tabindex="0">More</summary>`)],
    ["a button by its role", () => onScreen(`<div role="button" tabindex="0">Split</div>`)],
    ["a link by its role", () => onScreen(`<span role="link" tabindex="0">Entry</span>`)],
  ])("%s", async (_, where) => {
    await focus(where());
    expect((await press("Enter")).taken).toBe(false);
    expect(sent).toEqual([]);
  });

  it("a key pressed with Ctrl, Alt or the Windows key", async () => {
    for (const held of ["ctrlKey", "metaKey", "altKey"] as const) {
      expect((await press("Enter", { [held]: true })).taken).toBe(false);
      await press("j", { [held]: true });
    }
    expect(sent).toEqual([]);
    expect(title()).toBe("first");
  });

  it.each<[string, ReactNode]>([
    [
      "a menu",
      <Menu ariaLabel="Open it" trigger="Open" items={[{ label: "Sign out", onSelect() {} }]} />,
    ],
    ["a popover", <Popover label="Open" ariaLabel="Open it" children={() => <p>Reminders</p>} />],
  ])("%s that is open, which keeps j too", async (_, node) => {
    const remove = await beside(node);
    await act(async () => find('[aria-label="Open it"]').click());
    // A press on its padding leaves the focus on the page, and it stays open.
    await blur();
    expect(find(".dd-panel")).not.toBeNull();
    await press("Enter");
    await press("j");
    expect(sent).toEqual([]);
    expect(title()).toBe("first");
    await remove();
  });

  it("a key something else has handled", async () => {
    // Beside the screen and on it: whatever took the key has done with it.
    const places = [
      () => elsewhere(`<div tabindex="0">A list of its own</div>`),
      () => find("#acc-rec-props-h"),
    ];
    for (const where of places) {
      const el = where();
      el.addEventListener("keydown", (e) => e.preventDefault());
      await focus(el);
      await press("Enter");
      await press("j");
    }
    expect(sent).toEqual([]);
    expect(title()).toBe("first");
  });

  it("a key that is held down", async () => {
    await press("Enter", { repeat: true });
    expect(sent).toEqual([]);
  });

  it("a dialog over the screen, which keeps j and the arrows too", async () => {
    const remove = await beside(
      <Dialog title="Keyboard shortcuts" onClose={() => {}}>
        <p>Nothing to press here.</p>
      </Dialog>,
    );
    // The dialog itself, where a press on its text leaves the focus.
    await focus(find('[role="dialog"]'));
    for (const key of ["Enter", "j", "ArrowDown"]) expect((await press(key)).taken).toBe(false);
    // And with the focus nowhere, the dialog is still what the person is looking at.
    await blur();
    await press("Enter");
    await press("j");
    expect(sent).toEqual([]);
    expect(title()).toBe("first");
    await remove();
  });
});

describe("j, k and the arrows move between the transactions", () => {
  it("also with the focus on a line of the list, and while held", async () => {
    await focus(find(".acc-rec-line"));
    await press("j");
    expect(title()).toBe("second");
    await press("k");
    expect(title()).toBe("first");
    await press("ArrowDown", { repeat: true });
    expect(title()).toBe("second");
    await press("ArrowUp");
    expect(title()).toBe("first");
    expect(sent).toEqual([]);
  });
});
