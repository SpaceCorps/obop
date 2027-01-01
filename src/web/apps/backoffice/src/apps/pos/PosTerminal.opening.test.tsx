// @vitest-environment jsdom
// Opening the register while the opening cash the server proposes is slow or can't be loaded: what
// the person counted is what is sent, and the till's usual amount never passes for the last count.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setInstanceDefaults, setLanguage } from "@obop/ui";
import type { App } from "../../Chrome.tsx";
import { meta, type ModelMeta } from "../../api.ts";
import { DataProvider, useData } from "../../data.tsx";
import { PosRegister } from "./PosTerminal.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const REASON = "The database is resting";

let host: HTMLDivElement;
let root: Root;
/** The tills; each has a usual amount that is not what was counted when it last closed. */
let tills: { id: string; name: string; currency: string; default_opening_cash?: number }[];
/** What the server proposes for a till: the last count, or null when it has nothing to propose. */
let last: Record<string, number | null>;
let failing: boolean;
/** While true, the proposals wait in `waiting`, each with its till. */
let hold: boolean;
/** While true, the lists (of tills, sessions) are not answered at all. */
let listsHang: boolean;
let waiting: { till: string; go: () => void }[];
/** The tills a proposal was asked for, in order. */
let asked: string[];
/** The writes, in order. */
let sent: [string, Record<string, unknown>][];
let refusal: string;
let opened: Record<string, unknown>[];
let data: ReturnType<typeof useData>;
const notify = vi.fn();

const json = (body: unknown, status = 200) => Response.json(body, { status });
const ok = (value: unknown) => json({ value, denied: [] });
const page = (rows: unknown[]) => ok({ rows, total: rows.length });

async function serve(url: unknown, init?: RequestInit): Promise<Response> {
  const [path] = String(url).replace("/api/", "").split("?");
  const command = path!.replace("/", ".");
  if (command === "meta") return json({ modules: [], currency: "EUR" });
  const body = JSON.parse(String(init?.body ?? "{}")) as Record<string, unknown>;
  if (command === "pos_opening.propose") {
    const till = String(body.config);
    asked.push(till);
    // Answered as things are when it is asked.
    const reply = failing
      ? json({ error: REASON }, 500)
      : ok({ config: till, opening_cash: last[till] ?? null });
    if (hold) await new Promise<void>((go) => waiting.push({ till, go }));
    return reply;
  }
  if (!command.endsWith(".search")) sent.push([command, body]);
  else if (listsHang) await new Promise(() => undefined);
  switch (command) {
    case "pos_session.search":
      return page(opened);
    case "pos_config.search":
      return page(tills);
    case "pos_session.create": {
      if (refusal) return json({ error: refusal }, 409);
      const made = { ...body, id: "s1", state: "open", cashier: "Ada", opened_on: "" };
      opened.push(made);
      return ok(made);
    }
    default:
      return page([]);
  }
}

/** Lets everything that was answered land. The waits run on faked timers. */
const settle = async () => {
  for (let i = 0; i < 6; i++) await act(async () => vi.advanceTimersByTimeAsync(1));
};
const button = (label: string) =>
  [...host.querySelectorAll("button")].find((b) => b.textContent?.trim() === label);
const press = async (label: string) => {
  await act(async () => {
    button(label)!.focus();
    button(label)!.click();
  });
  await settle();
};
const box = () => host.querySelector<HTMLInputElement>("input")!;
const type = async (value: string) => {
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(box(), value);
    box().dispatchEvent(new Event("input", { bubbles: true }));
  });
};
const alert = () => host.querySelector("[role=alert]")?.textContent ?? "";
const says = () => host.querySelector("[role=status]")?.textContent ?? "";
const canOpen = () => !button("Open register")!.disabled;
/** The answers that wait now, or only the ones for one till. */
const release = async (till?: string) => {
  const now = waiting.filter((w) => !till || w.till === till);
  waiting = waiting.filter((w) => !now.includes(w));
  for (const w of now) w.go();
  await settle();
};
const readAgain = async () => {
  await act(async () => data.refreshAll());
  await settle();
};
const create = (till: string, cash: number) => [
  "pos_session.create",
  { config_id: till, opening_cash: cash },
];

function Data() {
  data = useData();
  return null;
}
async function open() {
  const names = ["pos_session", "pos_config", "product", "pos_order"];
  const models = names.map((name) => ({ name, fields: [], actions: [] }));
  const modules = [{ id: "pos", name: "Point of sale", models: models as unknown as ModelMeta[] }];
  await act(async () =>
    root.render(
      <DataProvider
        token="t"
        modules={modules}
        apps={[]}
        notify={notify}
        confirm={async () => true}
        linkFor={() => null}
      >
        <Data />
        <PosRegister app={{ id: "pos" } as unknown as App} go={() => undefined} />
      </DataProvider>,
    ),
  );
  await settle();
}

const COUNTER = { id: "c1", name: "Counter", currency: "EUR", default_opening_cash: 10000 };
const KIOSK = { id: "c2", name: "Kiosk", currency: "EUR", default_opening_cash: 5000 };
const TERRACE = { id: "c3", name: "Terrace", currency: "EUR", default_opening_cash: 3000 };
/** The box waits for an answer: no figure, no reason of an earlier failure, and no opening. */
const expectWaiting = () => {
  expect(box().value).toBe("");
  expect(box().placeholder).toBe("Loading…");
  expect(alert()).toBe("");
  expect(canOpen()).toBe(false);
};

beforeEach(async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  provideCatalogue("en", {});
  provideCatalogue("de", {});
  await setLanguage("en", false);
  sessionStorage.clear();
  tills = [COUNTER];
  last = { c1: 12345, c2: 6789 };
  failing = false;
  hold = false;
  listsHang = false;
  waiting = [];
  asked = [];
  sent = [];
  refusal = "";
  opened = [];
  notify.mockClear();
  vi.stubGlobal("fetch", vi.fn(serve));
  await meta("t");
  await setInstanceDefaults({ currency: "EUR" });
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  vi.unstubAllGlobals();
  vi.useRealTimers();
  await setLanguage("en", false);
});

describe("what the person typed", () => {
  it("is not replaced by a proposal that comes later", async () => {
    hold = true;
    await open();
    await type("77");
    await release();
    expect(box().value).toBe("77");
    await press("Open register");
    expect(sent).toEqual([create("c1", 7700)]);
  });

  it("is not replaced when the tills are read again", async () => {
    await open();
    await type("77");
    tills = [{ ...COUNTER }];
    last = { c1: 20000 };
    hold = true;
    await readAgain();
    expect(box().value).toBe("77");
    await release();
    expect(box().value).toBe("77");
    await press("Open register");
    expect(sent).toEqual([create("c1", 7700)]);
  });

  it("stays empty when it was emptied", async () => {
    hold = true;
    await open();
    await type("7");
    await type("");
    // Nothing is on the way for this box any more.
    expect(box().placeholder).toBe("");
    await release();
    expect(box().value).toBe("");
    hold = false;
    await readAgain();
    expect(box().value).toBe("");
    expect(canOpen()).toBe(false);
  });

  it("stays, with its amount, when the language changes", async () => {
    await open();
    await type("1,234.50");
    await act(async () => setLanguage("de", false));
    await settle();
    expect(box().value).toBe("1,234.50");
    await press("Open register");
    expect(sent).toEqual([create("c1", 123450)]);
  });

  it("stays when the same till is pressed, and goes with another till", async () => {
    tills = [COUNTER, KIOSK];
    await open();
    await type("77");
    await press("Counter");
    expect(box().value).toBe("77");
    await press("Kiosk");
    expect(box().value).toBe("67.89");
    await press("Counter");
    expect(box().value).toBe("123.45");
    expect(sent).toEqual([]);
  });
});

describe("the proposed opening cash is not there", () => {
  it("says it is loading, and does not open with the usual amount", async () => {
    hold = true;
    await open();
    expect(box().value).toBe("");
    expect(box().placeholder).toBe("Loading…");
    expect(says()).toBe("Loading");
    expect(canOpen()).toBe(false);
    await release();
    expect(box().value).toBe("123.45");
    expect(box().placeholder).toBe("");
    expect(says()).toBe("");
    expect(canOpen()).toBe(true);
  });

  it("gives the reason when it fails, and opens with what was counted", async () => {
    failing = true;
    await open();
    expect(alert()).toContain("Could not load records");
    expect(alert()).toContain(REASON);
    expect(box().value).toBe("");
    expect(says()).toBe("");
    expect(canOpen()).toBe(false);
    await type("98.10");
    await press("Open register");
    expect(sent).toEqual([create("c1", 9810)]);
  });

  it("loads it with Try again, in vain and then right, and keeps the focus on the page", async () => {
    failing = true;
    await open();
    await press("Try again");
    expect(alert()).toContain(REASON);
    failing = false;
    hold = true;
    await press("Try again");
    // The button that was pressed is gone while it loads.
    expect(button("Try again")).toBeUndefined();
    expect(says()).toBe("Loading");
    expect(document.activeElement?.getAttribute("aria-labelledby")).toBe("pos-open-title");
    expect(asked).toHaveLength(3);
    await release();
    expect(alert()).toBe("");
    expect(box().value).toBe("123.45");
    await press("Open register");
    expect(sent).toEqual([create("c1", 12345)]);
  });

  it("does not replace what was typed before Try again", async () => {
    failing = true;
    await open();
    await type("77");
    failing = false;
    await press("Try again");
    expect(alert()).toBe("");
    expect(box().value).toBe("77");
  });

  it("does not keep an older proposal when reading it again fails", async () => {
    await open();
    expect(box().value).toBe("123.45");
    failing = true;
    await readAgain();
    expect(alert()).toContain(REASON);
    expect(box().value).toBe("");
    expect(canOpen()).toBe(false);
  });
});

describe("two answers", () => {
  it("of two tills: the one of the till that is chosen counts", async () => {
    tills = [COUNTER, KIOSK];
    hold = true;
    await open();
    await press("Kiosk");
    await release("c1");
    expect(box().value).toBe("");
    expect(canOpen()).toBe(false);
    await release("c2");
    expect(box().value).toBe("67.89");
    await press("Counter");
    // Nothing of the other till while its own answer is on the way.
    expect(box().value).toBe("");
    await release("c1");
    await press("Open register");
    expect(sent).toEqual([create("c1", 12345)]);
  });

  it("of one till: an older one never replaces a newer one", async () => {
    hold = true;
    await open();
    last = { c1: 20000 };
    await readAgain();
    expect(waiting).toHaveLength(2);
    const [older, newer] = waiting;
    newer!.go();
    await settle();
    expect(box().value).toBe("200.00");
    older!.go();
    await settle();
    expect(box().value).toBe("200.00");
  });
});

describe("an answer from before", () => {
  beforeEach(() => {
    tills = [COUNTER, KIOSK, TERRACE];
    last = { c1: 15000, c2: 6789, c3: 3333 };
  });

  it("does not count on coming back to a till before the other till answered", async () => {
    await open();
    expect(box().value).toBe("150.00");
    last.c1 = 22200;
    hold = true;
    await press("Kiosk");
    expectWaiting();
    await press("Counter");
    expectWaiting();
    await press("Open register");
    expect(sent).toEqual([]);
    await release("c1");
    expect(box().value).toBe("222.00");
    await release("c2");
    expect(box().value).toBe("222.00");
    await press("Open register");
    expect(sent).toEqual([create("c1", 22200)]);
  });

  it("does not count after a round over three tills, and a typed amount opens", async () => {
    await open();
    hold = true;
    for (const name of ["Kiosk", "Terrace", "Counter"]) {
      await press(name);
      expectWaiting();
    }
    await release("c3");
    await release("c2");
    expectWaiting();
    await type("31.30");
    expect(canOpen()).toBe(true);
    await release("c1");
    expect(box().value).toBe("31.30");
    await press("Open register");
    expect(sent).toEqual([create("c1", 3130)]);
  });

  it("does not count when it was a failure", async () => {
    failing = true;
    await open();
    expect(alert()).toContain(REASON);
    failing = false;
    hold = true;
    await press("Kiosk");
    await press("Counter");
    expectWaiting();
    await release("c1");
    expect(box().value).toBe("150.00");
  });

  it("does not count when Try again brought it", async () => {
    failing = true;
    await open();
    failing = false;
    await press("Try again");
    expect(box().value).toBe("150.00");
    hold = true;
    await press("Kiosk");
    await press("Counter");
    expectWaiting();
  });

  it("does not count when it comes late, after quick switches there and back", async () => {
    hold = true;
    await open();
    for (const name of ["Kiosk", "Counter", "Kiosk", "Counter"]) await press(name);
    const [first, , second, , newest] = waiting;
    expect(asked).toEqual(["c1", "c2", "c1", "c2", "c1"]);
    first!.go();
    second!.go();
    await release("c2");
    expectWaiting();
    newest!.go();
    await settle();
    expect(box().value).toBe("150.00");
  });

  it("does not count while everything is read again, before the tills are there", async () => {
    await open();
    last.c1 = 22200;
    hold = true;
    listsHang = true;
    await readAgain();
    expectWaiting();
    await release("c1");
    expect(box().value).toBe("222.00");
    expect(asked).toEqual(["c1", "c1"]);
  });
});

describe("a normal opening", () => {
  it("asks once and sends the till with the proposed amount, as shown", async () => {
    await open();
    expect(box().value).toBe("123.45");
    expect(alert()).toBe("");
    await press("Open register");
    expect(asked).toEqual(["c1"]);
    expect(sent).toEqual([create("c1", 12345)]);
    expect(notify).not.toHaveBeenCalled();
  });

  it("starts at zero for a till without a usual amount that never closed", async () => {
    tills = [{ id: "c1", name: "Counter", currency: "EUR" }];
    last = {};
    await open();
    expect(box().value).toBe("0.00");
    await press("Open register");
    expect(sent).toEqual([create("c1", 0)]);
  });

  it("takes a newer count when the tills are read again and nothing was typed", async () => {
    await open();
    last = { c1: 20000 };
    hold = true;
    await readAgain();
    // The older count can't be confirmed meanwhile.
    expectWaiting();
    await release();
    expect(box().value).toBe("200.00");
  });

  it("writes the proposed amount in the language of the screen", async () => {
    await open();
    await act(async () => setLanguage("de", false));
    await settle();
    expect(box().value).toBe("123,45");
    await press("Open register");
    expect(sent).toEqual([create("c1", 12345)]);
  });

  it("keeps the count when the server refuses, for a second try", async () => {
    refusal = "Not now";
    await open();
    await type("77");
    await press("Open register");
    expect(notify.mock.calls).toEqual([["Not now", "error"]]);
    expect(box().value).toBe("77");
    refusal = "";
    await press("Open register");
    expect(sent).toEqual([create("c1", 7700), create("c1", 7700)]);
  });
});
