// @vitest-environment jsdom
// Match transactions after "Undo match": the transaction still names the entry, but nothing uses
// it, so it is offered again. An entry that another transaction is matched to is not, nor one that
// another names and is booked as. And what the Enter key books in a narrow window, where the list
// and the transaction are two screens.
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
const screen = vi.hoisted(() => ({ narrow: false }));
vi.mock("../../media.ts", async (original) => ({
  ...(await original<object>()),
  useMedia: () => screen.narrow,
}));

const LINE = "accounting_bank_statement_line";
const module: ModuleMeta = { id: "accounting", name: "Accounting", models: [] };
const app = { id: "accounting", name: "Accounting", color: "#000000", module } as App;
const route = { app: "accounting", model: LINE, view: "reconcile", id: "", section: "" } as Route;

type Filter = { field: string; op: string; value: unknown };
type Body = Record<string, unknown> & { filter?: Filter[]; offset?: number; limit?: number };

let tables: Record<string, Row[]>;
/** The entry each booked transaction is booked as. */
let booked: Record<string, string>;
/** The answer to a request that is refused or held back; null: the normal one. */
let instead: (command: string, body: Body) => Promise<Response | null> | null;
let sent: string[];
/** The transactions the server was asked the booking of. */
let asked: string[];
/** Every request, as `model.command`. */
let requests: string[];
let container: HTMLDivElement;
let root: Root;

const add = (id: string, more: object = {}, state = "posted") => {
  tables.accounting_move_line!.push({
    id,
    account_id: "1940",
    move_id: `entry ${id}`,
    label: id,
    debit: 10_000,
    credit: 0,
    entry_state: state,
    settled: false,
    ...more,
  } as Row);
  tables.accounting_move!.push({
    id: `entry ${id}`,
    state,
    journal_id: "bank",
  } as Row);
};
const transaction = (id: string, more: object = {}) =>
  void tables[LINE]!.push({
    id,
    journal_id: "bank",
    date: "2026-09-01",
    label: id,
    amount: 10_000,
    state: "unmatched",
    move_line_id: null,
    settles_line_id: null,
    ...more,
  } as Row);
const row = (id: string) => tables[LINE]!.find((r) => r.id === id)!;
/** An entry `bank_matching.book` made for this transaction, which is still to match. */
const book = (line: string, id: string) => {
  add(id, {}, "draft");
  booked[line] = `entry ${id}`;
};

const refused = (error: string, status = 400) => Response.json({ error }, { status });
const answer = (value: unknown) => Response.json({ value, denied: [] });
const holds = (r: Row, f: Filter) =>
  f.op === "in" ? (f.value as unknown[]).includes(r[f.field]) : r[f.field] === f.value;

async function server(path: string, body: Body): Promise<Response> {
  const [, model = "", command = ""] = /\/api\/(\w+)\/(\w+)/.exec(path) ?? [];
  requests.push(`${model}.${command}`);
  if (command === "get") asked.push(String(body.bank_line));
  const other = await instead(`${model}.${command}`, body);
  if (other) return other;
  if (command === "suggest") return answer({ suggestions: [] });
  if (command === "get") {
    const move = booked[String(body.bank_line)];
    return answer({ bank_line_id: body.bank_line, booked: !!move, ...(move && { move_id: move }) });
  }
  if (command !== "search") {
    sent.push(`${model}.${command} ${JSON.stringify(body)}`);
    if (command === "book") {
      book(String(body.bank_line), "made");
      return answer({ move_id: "entry made" });
    }
    const line = row(String(body.id));
    if (command === "match") line.state = "matched";
    if (command === "update") Object.assign(line, body);
    return answer(line);
  }
  if (body.aggregate) return answer({ groups: [], total: 0 });
  const rows = (tables[model] ?? []).filter((r) => (body.filter ?? []).every((f) => holds(r, f)));
  const from = body.offset ?? 0;
  return answer({ rows: rows.slice(from, from + (body.limit ?? 50)), total: rows.length });
}

const wait = (ms: number) => act(async () => vi.advanceTimersByTimeAsync(ms));
const settle = async () => {
  for (let i = 0; i < 8; i++) await wait(0);
};
const until = async (ready: () => boolean) => {
  for (let i = 0; i < 300 && !ready(); i++) await wait(10);
  expect(ready()).toBe(true);
};

const part = () => document.querySelector<HTMLElement>(".acc-rec-props")!;
const waiting = () => !part() || !!part().querySelector(".skel");
/** The items offered, by their label. */
const offered = () =>
  [...part().querySelectorAll(".acc-prop strong")].map((e) => e.textContent?.split(" · ").at(-1));
const title = () => document.querySelector(".acc-rec-title")?.textContent;
const press = async (key: string) => {
  await act(async () => {
    (document.activeElement ?? document.body).dispatchEvent(
      new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }),
    );
  });
  await settle();
};
const next = async (key: string, name: string) => {
  await press(key);
  await until(() => title() === name && !waiting());
};

const draw = () =>
  act(async () =>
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
async function open(ready = () => !waiting()) {
  root = createRoot(container);
  await draw();
  await until(ready);
}
const leave = () => act(async () => root.unmount());

beforeEach(async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  screen.narrow = false;
  provideCatalogue("en", {});
  await setLanguage("en", false);
  localStorage.clear();
  backoff.delays = [0, 0];
  instead = () => null;
  sent = [];
  asked = [];
  requests = [];
  booked = {};
  tables = {
    accounting_journal: [
      { id: "bank", name: "Bank", kind: "bank", active: true, default_account_id: "1940" } as Row,
    ],
    accounting_account: [
      { id: "1510", code: "1510", name: "Receivables", account_type: "asset_receivable" } as Row,
      { id: "1940", code: "1940", name: "Bank account", account_type: "asset_cash" } as Row,
      { id: "4970", code: "4970", name: "Bank charges", account_type: "expense" } as Row,
    ],
    accounting_move_line: [],
    accounting_move: [],
    [LINE]: [],
  };
  transaction("first");
  transaction("second");
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) =>
      server(String(url), JSON.parse(String(init?.body ?? "{}")) as Body),
    ),
  );
  container = document.body.appendChild(document.createElement("div"));
});
afterEach(async () => {
  await leave();
  document.body.replaceChildren();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

describe("after Undo match", () => {
  beforeEach(() => {
    add("open", { account_id: "1510" });
    add("entry");
  });

  it("offers the entry again, first, to its own transaction and to others", async () => {
    await open();
    expect(offered()).toEqual(["entry", "open"]);
    await press("Enter");
    await until(() => title() === "second" && !waiting());
    expect(offered()).toEqual(["open"]);
    await leave();

    // What the action does: the state goes back, the entry stays named.
    row("first").state = "unmatched";
    expect(row("first").move_line_id).toBe("entry");
    await open();
    expect(offered()).toEqual(["entry", "open"]);
    await next("j", "second");
    expect(offered()).toEqual(["entry", "open"]);
    await next("k", "first");
    sent = [];
    await press("Enter");
    expect(sent).toEqual([
      `${LINE}.update {"id":"first","move_line_id":"entry"}`,
      `${LINE}.match {"id":"first"}`,
    ]);
  });

  it.each(["matched", "reconciled"])(
    "keeps an entry hidden that another is %s to",
    async (state) => {
      row("first").move_line_id = "entry";
      transaction("third", { state, move_line_id: "entry" });
      await open();
      expect(offered()).toEqual(["open"]);
      await next("j", "second");
      expect(offered()).toEqual(["open"]);
    },
  );

  it("keeps an item hidden that a transaction still to match pays", async () => {
    row("second").settles_line_id = "open";
    await open();
    expect(offered()).toEqual(["entry"]);
  });

  it("finds the one that is matched behind others that only name an entry", async () => {
    for (let i = 0; i < 20; i++) transaction(`old ${i}`, { amount: 5, move_line_id: "entry" });
    add("used");
    transaction("third", { state: "matched", move_line_id: "used" });
    await open();
    expect(offered()).toEqual(["entry", "open"]);
  });

  it("finds it behind many that are matched too", async () => {
    add("busy");
    for (let i = 0; i < 600; i++)
      transaction(`old ${i}`, { state: "matched", move_line_id: "busy" });
    transaction("third", { state: "matched", move_line_id: "entry" });
    await open();
    expect(offered()).toEqual(["open"]);
  });
});

describe("a transaction that is booked but still to match", () => {
  beforeEach(() => add("other"));

  it.each<[string, string | null, string[]]>([
    ["names its entry", "made", ["other"]],
    // Only the server could tell: the screen does not guess whose booking an entry is.
    ["doesn't name its entry", null, ["other", "made"]],
  ])("is offered its entry first when it %s", async (_, names, others) => {
    book("second", "made");
    row("second").move_line_id = names;
    await open();
    expect(offered()).toEqual(others);
    await next("j", "second");
    expect(offered()).toEqual(["made", "other"]);
    await press("Enter");
    expect(sent).toEqual([
      `${LINE}.update {"id":"second","move_line_id":"made"}`,
      `${LINE}.match {"id":"second"}`,
    ]);
  });

  it("is offered its entry first, however many others have the amount", async () => {
    for (let i = 0; i < 60; i++) add(`free ${i}`);
    book("first", "made");
    await open();
    expect(offered()).toHaveLength(21);
    expect(offered()[0]).toBe("made");
  });

  it("is offered its entry when another transaction names it too", async () => {
    book("first", "made");
    row("second").move_line_id = "made";
    await open();
    expect(offered()).toEqual(["made", "other"]);
  });

  it("leaves the other side of a transfer to the other bank account", async () => {
    // Booked from "out", against this bank account: "first" is the money coming in.
    transaction("out", { journal_id: "savings", amount: -10_000 });
    book("out", "made");
    await open();
    expect(offered()).toEqual(["other", "made"]);
  });

  it("is offered its entry again when the match after booking was refused", async () => {
    tables.accounting_move_line = [];
    await open();
    const account = document.querySelector<HTMLSelectElement>(".acc-book-form select")!;
    await act(async () => {
      account.value = "4970";
      account.dispatchEvent(new Event("change", { bubbles: true }));
    });
    instead = async (command) => (command === `${LINE}.match` ? refused("Not now") : null);
    await act(async () => account.closest("form")!.requestSubmit());
    await settle();
    await until(() => title() === "first" && !waiting());
    expect(row("first")).toMatchObject({ state: "unmatched", move_line_id: "made" });
    expect(offered()).toEqual(["made"]);
    await next("j", "second");
    expect(offered()).toEqual([]);
    instead = () => null;
    await next("k", "first");
    await press("Enter");
    expect(row("first").state).toBe("matched");
  });

  it("does not show a late answer on the next transaction", async () => {
    book("second", "made");
    let go!: () => void;
    const held = new Promise<null>((done) => (go = () => done(null)));
    instead = (_, body) => (body.bank_line === "first" ? held : null);
    await open(() => asked.length > 0);
    expect(offered()).toEqual([]);
    await press("Enter");
    expect(sent).toEqual([]);
    await next("j", "second");
    expect(offered()).toEqual(["made", "other"]);
    await act(async () => go());
    await settle();
    expect(title()).toBe("second");
    expect(offered()).toEqual(["made", "other"]);
  });
});

describe("when it cannot be read which entries are used", () => {
  const alert = () => part().querySelector('[role="alert"]');
  const tryAgain = async () => {
    const button = [...part().querySelectorAll("button")].find(
      (b) => b.textContent?.trim() === "Try again",
    )!;
    await act(async () => button.click());
    await until(() => !waiting());
  };
  /** Whether a search asks for exactly this, in a filter on `field`. */
  const about = (body: Body, field: string, value: unknown) =>
    !!body.filter?.some(
      (f) => f.field === field && JSON.stringify([f.value].flat()) === JSON.stringify([value]),
    );

  it.each<[string, string, string]>([
    ["its entry", "move_id", "entry made"],
    ["who is matched to its entry", "move_line_id", "made"],
    ["who pays its entry", "settles_line_id", "made"],
  ])("offers a booked transaction no other entry when %s cannot be read", async (_, field, id) => {
    // The server accepts no other, and trying one would make the transaction name that one.
    add("other");
    book("first", "made");
    row("first").move_line_id = "made";
    instead = async (_command, body) => (about(body, field, id) ? refused("It broke", 500) : null);
    await open();
    expect(offered()).toEqual([]);
    expect(alert()?.textContent).toContain("Could not load records");
    await press("Enter");
    expect(sent).toEqual([]);
    expect(row("first").move_line_id).toBe("made");
    instead = () => null;
    await tryAgain();
    expect(offered()).toEqual(["made", "other"]);
    expect(alert()).toBeNull();
  });

  const booking = "bank_matching.get";
  it.each<[string, () => Response]>([
    ["the server has no such command", () => refused("unknown command", 404)],
    ["the person may not ask", () => refused("bank matching needs the accounting.user group", 403)],
    ["the server fails", () => refused("It broke", 500)],
    ["it wants an approval", () => Response.json({ plan_id: "p" }, { status: 202 })],
  ])("offers nothing when its own booking cannot be read: %s", async (_, reply) => {
    // Another entry could be taken for its own, or an open item paid a second time.
    add("other");
    add("open", { account_id: "1510" });
    book("first", "made");
    instead = async (command, body) =>
      command === booking && body.bank_line === "first" ? reply() : null;
    await open();
    expect(offered()).toEqual([]);
    expect(alert()?.textContent).toContain("Could not load records");
    await press("Enter");
    expect(sent).toEqual([]);
    // Booking to an account by hand goes on, and so do the other transactions.
    expect(document.querySelector(".acc-book-form select")).not.toBeNull();
    await next("j", "second");
    expect(offered()).toEqual(["other", "made", "open"]);
    await next("k", "first");
    instead = () => null;
    await tryAgain();
    expect(offered()).toEqual(["made", "other", "open"]);
  });

  it("offers nothing when the booking of another that names an entry cannot be read", async () => {
    // "entry" would be hidden without a word, and Enter would pay the open item.
    add("entry");
    add("open", { account_id: "1510" });
    row("first").move_line_id = "entry";
    row("second").move_line_id = "entry";
    instead = async (command, body) =>
      command === booking && body.bank_line === "second" ? refused("It broke", 500) : null;
    await open();
    expect(offered()).toEqual([]);
    expect(alert()?.textContent).toContain("Could not load records");
    await press("Enter");
    expect(sent).toEqual([]);
    instead = () => null;
    await tryAgain();
    expect(offered()).toEqual(["entry", "open"]);
    expect(alert()).toBeNull();
  });

  it("offers an undone entry after trying again, and asks about the bookings again", async () => {
    add("entry");
    row("first").move_line_id = "entry";
    row("second").move_line_id = "entry";
    instead = async (command, body) =>
      command === "bank_matching.get" || about(body, "move_line_id", "entry")
        ? refused("It broke", 500)
        : null;
    await open();
    expect(offered()).toEqual([]);
    expect(alert()).not.toBeNull();
    instead = () => null;
    asked = [];
    await tryAgain();
    expect(asked.toSorted()).toEqual(["first", "second"]);
    expect(offered()).toEqual(["entry"]);
  });

  it("offers nothing when a later page of those that name an entry fails", async () => {
    add("busy");
    add("entry");
    for (let i = 0; i < 600; i++)
      transaction(`old ${i}`, { state: "matched", move_line_id: "busy" });
    transaction("third", { state: "matched", move_line_id: "entry" });
    instead = async (_command, body) => (body.offset === 500 ? refused("It broke", 500) : null);
    await open();
    expect(offered()).toEqual([]);
    expect(alert()).not.toBeNull();
  });

  it("does not show a late failure on the next transaction", async () => {
    add("other");
    book("first", "made");
    let go!: () => void;
    const held = new Promise<Response>((done) => (go = () => done(refused("It broke", 500))));
    let reached = false;
    instead = (_command, body) => {
      if (!about(body, "move_id", "entry made")) return null;
      reached = true;
      return held;
    };
    await open(() => reached);
    await next("j", "second");
    const before = offered();
    expect(before).toContain("other");
    await act(async () => go());
    await settle();
    expect(title()).toBe("second");
    expect(offered()).toEqual(before);
    expect(alert()).toBeNull();
  });

  it("offers an entry that is undone while it is checked only after a new look", async () => {
    add("entry");
    transaction("third", { state: "matched", move_line_id: "entry" });
    let go!: () => void;
    // Read while "third" was matched, answered after the undo.
    const old = answer({ rows: [{ ...row("third") }], total: 1 });
    const held = new Promise<Response>((done) => (go = () => done(old)));
    let reached = false;
    instead = (_command, body) => {
      if (reached || !about(body, "move_line_id", "entry")) return null;
      reached = true;
      return held;
    };
    await open(() => reached);
    row("third").state = "unmatched";
    await act(async () => go());
    await until(() => !waiting());
    expect(offered()).toEqual([]);
    await next("j", "second");
    expect(offered()).toEqual(["entry"]);
    await next("k", "first");
    expect(offered()).toEqual(["entry"]);
  });
});

describe("the number of requests", () => {
  const many = (more: (i: number) => object) => {
    for (let i = 0; i < 298; i++) transaction(`t${i}`, more(i));
  };

  it("asks about the opened one only when 300 of the amount name nothing", async () => {
    // A free entry with the note and the reference of a booking, which every label equals.
    add("free");
    Object.assign(tables.accounting_move![0]!, {
      narration: "Bank statement line",
      reference: "Subscription",
    });
    many(() => ({ label: "Subscription" }));
    await open();
    expect(offered()).toEqual(["free"]);
    expect(asked).toEqual(["first"]);
    // Its booking, the two lists, who uses the item, who pays it, the invoices and the entry.
    const before = requests.length;
    asked = [];
    await next("j", "second");
    expect(asked).toEqual(["second"]);
    expect(requests.slice(before)).toHaveLength(7);
  });

  it("asks about 20 others at most when 300 of the amount name an entry each", async () => {
    many((i) => {
      add(`e${i}`);
      return { move_line_id: `e${i}` };
    });
    // Its own entry is named by another one as well, behind many.
    row("first").move_line_id = "e49";
    await open();
    expect(asked).toHaveLength(21);
    expect(new Set(asked).size).toBe(21);
    expect(asked[0]).toBe("first");
    expect(offered()).toHaveLength(20);
    expect(offered()).toContain("e49");
  });

  it("hides an entry that more transactions name than are asked about", async () => {
    add("free");
    add("other");
    many(() => ({ move_line_id: "free" }));
    await open();
    expect(asked).toHaveLength(21);
    expect(offered()).toEqual(["other"]);
  });

  it("asks once about a transaction that is on both lists", async () => {
    book("first", "made");
    row("second").move_line_id = "made";
    await open();
    expect(asked.toSorted()).toEqual(["first", "second"]);
  });
});

describe("the Enter key in a narrow window", () => {
  const matched = (id: string) => [
    `${LINE}.update {"id":"${id}","move_line_id":"entry"}`,
    `${LINE}.match {"id":"${id}"}`,
  ];
  const inList = () => !!document.querySelector(".acc-rec-list") && !title();
  const click = async (label: string) => {
    const button = [...document.querySelectorAll("button")].find((b) =>
      b.textContent?.includes(label),
    )!;
    await act(async () => button.click());
    await settle();
  };
  const openFirst = async () => {
    await open(inList);
    await click("first");
    await until(() => title() === "first" && !waiting());
  };

  beforeEach(() => {
    screen.narrow = true;
    add("entry");
  });

  it("books nothing once the transaction is closed, nor after moving on in the list", async () => {
    await openFirst();
    await click("Back to the list");
    expect(inList()).toBe(true);
    await press("Enter");
    expect(sent).toEqual([]);
    await press("j");
    await press("Enter");
    expect(sent).toEqual([]);
  });

  it("books nothing when the window got narrow and shows the list", async () => {
    screen.narrow = false;
    await open();
    screen.narrow = true;
    await draw();
    expect(inList()).toBe(true);
    await press("Enter");
    expect(sent).toEqual([]);
  });

  it("waits for the proposals of the transaction moved to, then takes the first", async () => {
    await openFirst();
    let answerNow = () => {};
    const held = new Promise<null>((done) => (answerNow = () => done(null)));
    instead = (command) => (command === "accounting_move_line.search" ? held : null);
    await press("j");
    await press("Enter");
    expect(title()).toBe("second");
    expect(sent).toEqual([]);
    answerNow();
    await until(() => !waiting());
    await press("Enter");
    expect(sent).toEqual(matched("second"));
  });

  it("books the transaction on screen once, and nothing more from the list after it", async () => {
    await openFirst();
    await press("Enter");
    await until(inList);
    await press("Enter");
    expect(sent).toEqual(matched("first"));
  });
});
