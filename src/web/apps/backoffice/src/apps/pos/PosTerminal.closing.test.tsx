// @vitest-environment jsdom
// Closing the register when its figures are slow or can't be loaded: it says so, shows nothing as 0
// that isn't known, and can't be closed before the session and the unfinished sales are known.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setInstanceDefaults, setLanguage } from "@obop/ui";
import type { App } from "../../Chrome.tsx";
import { meta, type ModelMeta } from "../../api.ts";
import { DataProvider } from "../../data.tsx";
import { PosRegister } from "./PosTerminal.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

/** The three reads of the dialog: the session, its paid sales and its unfinished ones. */
type Read = "session" | "paid" | "draft";
const READS: Read[] = ["session", "paid", "draft"];
const REASON = "The database is resting";

let host: HTMLDivElement;
let root: Root;
/** What fails now. */
let failing: Read[];
/** While true, the answers of the reads wait in `waiting`. */
let hold: boolean;
let waiting: (() => void)[];
let asked: Read[];
/** The writes, in order. */
let sent: [string, Record<string, unknown>][];
/** The sales nobody finished. */
let drafts: string[];
/** A sale the server refuses to cancel. */
let stuck: string;
/** What the server answers to the closing. */
let closing: () => Response;
const notify = vi.fn();

const json = (body: unknown, status = 200) => Response.json(body, { status });
const ok = (value: unknown) => json({ value, denied: [] });
const page = (rows: unknown[], total = rows.length) => ok({ rows, total });

async function serve(url: unknown, init?: RequestInit): Promise<Response> {
  const [path] = String(url).replace("/api/", "").split("?");
  const command = path!.replace("/", ".");
  if (command === "meta") return json({ modules: [], currency: "EUR" });
  const body = JSON.parse(String(init?.body ?? "{}")) as Record<string, unknown>;
  const filter = (body.filter ?? []) as { field: string; value: string }[];
  const state = filter.find((f) => f.field === "state")?.value;
  const read = command === "pos_session.get" ? "session" : (state as Read | undefined);
  if (read) {
    asked.push(read);
    // Answered as things are when it is asked.
    const reply = failing.includes(read)
      ? json({ error: REASON }, 500)
      : read === "session"
        ? ok({ id: "s1", opening_cash: 10000, cash_moved: 0, expected_cash: 12500 })
        : read === "paid"
          ? page([{ id: "p" }], 7)
          : page(drafts.map((id) => ({ id, receipt_number: `R-${id}`, total: 700 })));
    if (hold) await new Promise<void>((go) => waiting.push(go));
    return reply;
  }
  if (!command.endsWith(".search")) sent.push([command, body]);
  switch (command) {
    case "pos_session.search":
      return page([{ id: "s1", state: "open", config_id: "c1", cashier: "Ada", opened_on: "" }]);
    case "pos_config.search":
      return page([{ id: "c1", name: "Counter", currency: "EUR" }]);
    case "pos_order.cancel":
      if (body.id === stuck) return json({ error: "This sale is locked" }, 409);
      drafts = drafts.filter((id) => id !== body.id);
      return ok({});
    case "pos_session.update":
      return closing();
    default:
      return page([]);
  }
}

const settle = async () => {
  for (let i = 0; i < 6; i++) await act(async () => new Promise((r) => setTimeout(r, 0)));
};
const dialog = () => document.querySelector<HTMLElement>("[role=dialog]");
const button = (label: string) =>
  [...(dialog() ?? host).querySelectorAll("button")].find((b) => b.textContent?.trim() === label);
const press = async (label: string) => {
  await act(async () => {
    button(label)!.focus();
    button(label)!.click();
  });
  await settle();
};
const alert = () => dialog()?.querySelector("[role=alert]")?.textContent ?? "";
const figures = () =>
  [...dialog()!.querySelectorAll(".pos-sum > div")].map((r) =>
    [...r.children].map((c) => c.textContent).join(": "),
  );
const field = (label: string) =>
  [...dialog()!.querySelectorAll<HTMLInputElement>("input, textarea")].find((i) =>
    i.labels?.[0]?.textContent?.startsWith(label),
  )!;
const type = async (label: string, value: string) => {
  const box = field(label);
  await act(async () => {
    Object.getOwnPropertyDescriptor(Object.getPrototypeOf(box), "value")!.set!.call(box, value);
    box.dispatchEvent(new Event("input", { bubbles: true }));
  });
};
const release = async () => {
  hold = false;
  for (const go of waiting.splice(0)) go();
  await settle();
};
const canClose = () => !button("Close register")!.disabled;

const ALL = [
  "Sales in this session: 7",
  "Opening cash: €100.00",
  "Cash taken: €25.00",
  "Expected in the drawer: €125.00",
];

/** The register with the close dialog open. */
async function open() {
  const models = ["pos_session", "pos_config", "product", "pos_order"].map((name) => ({
    name,
    fields: [],
    actions: [],
  }));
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
        <PosRegister app={{ id: "pos" } as unknown as App} go={() => undefined} />
      </DataProvider>,
    ),
  );
  await settle();
  await press("Close register");
}

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  sessionStorage.clear();
  failing = [];
  hold = false;
  waiting = [];
  asked = [];
  sent = [];
  drafts = [];
  stuck = "";
  closing = () => ok({});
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
});

describe("the figures of the register can't be loaded", () => {
  it("gives the reason and Try again when the session can't be read", async () => {
    failing = ["session"];
    await open();
    expect(alert()).toContain("Could not load records");
    expect(alert()).toContain(REASON);
    expect(dialog()!.querySelector(".skeleton")).toBeNull();
    expect(figures()).toEqual([]);
    await type("Cash counted", "125");
    expect(canClose()).toBe(false);
    // In vain, then right.
    await press("Try again");
    expect(alert()).toContain(REASON);
    failing = [];
    await press("Try again");
    expect(alert()).toBe("");
    expect(figures()).toEqual(ALL);
    expect(field("Cash counted").value).toBe("125");
    expect(canClose()).toBe(true);
  });

  it("still lets the person keep selling", async () => {
    failing = [...READS];
    await open();
    expect(alert()).toContain(REASON);
    await press("Keep selling");
    expect(dialog()).toBeNull();
    expect(sent).toEqual([]);
  });

  it("does not call an unknown number of sales 0, and closes without it", async () => {
    failing = ["paid"];
    await open();
    expect(figures()).toEqual(["Sales in this session: —", ...ALL.slice(1)]);
    expect(alert()).toContain(REASON);
    await type("Cash counted", "125");
    await press("Close register");
    expect(sent).toEqual([
      ["pos_session.update", { id: "s1", closing_cash: 12500, state: "closed" }],
    ]);
  });

  it("can't be closed while the unfinished sales aren't known", async () => {
    failing = ["draft"];
    drafts = ["a"];
    await open();
    expect(figures()).toEqual(ALL);
    expect(alert()).toContain(REASON);
    await type("Cash counted", "125");
    expect(canClose()).toBe(false);
    failing = [];
    await press("Try again");
    expect(alert()).toBe("");
    expect(dialog()!.textContent).toContain("R-a (€7.00)");
    expect(canClose()).toBe(false);
  });

  it("keeps the count and the note, and puts the focus on the dialog, with Try again", async () => {
    failing = ["session", "draft"];
    await open();
    await type("Cash counted", "120");
    await type("Note", "Change given twice");
    const count = field("Cash counted");
    failing = [];
    hold = true;
    await press("Try again");
    expect(document.activeElement).toBe(dialog());
    // While it reads there is no second Try again, and nothing to close with.
    expect(button("Try again")).toBeUndefined();
    expect(asked).toHaveLength(6);
    expect(canClose()).toBe(false);
    expect(field("Cash counted")).toBe(count);
    await release();
    expect(asked).toHaveLength(6);
    expect(document.activeElement).toBe(dialog());
    expect(field("Cash counted").value).toBe("120");
    expect(field("Note").value).toBe("Change given twice");
    expect(dialog()!.textContent).toContain("€5.00 is missing from the drawer.");
    expect(canClose()).toBe(true);
  });
});

describe("reading again after Cancel unfinished sales", () => {
  it("offers neither the old sales nor closing when that fails, and cancels each once", async () => {
    drafts = ["a", "b"];
    await open();
    await type("Cash counted", "125");
    failing = [...READS];
    await press("Cancel unfinished sales");
    expect(alert()).toContain(REASON);
    expect(figures()).toEqual([]);
    expect(dialog()!.textContent).not.toContain("R-a");
    expect(button("Cancel unfinished sales")).toBeUndefined();
    expect(canClose()).toBe(false);
    expect(field("Cash counted").value).toBe("125");
    failing = [];
    await press("Try again");
    expect(canClose()).toBe(true);
    expect(sent).toEqual([
      ["pos_order.cancel", { id: "a" }],
      ["pos_order.cancel", { id: "b" }],
    ]);
  });

  it("can't cancel a second time while the sales are read again", async () => {
    drafts = ["a"];
    await open();
    hold = true;
    await press("Cancel unfinished sales");
    expect(asked).toHaveLength(6);
    expect(button("Cancel unfinished sales")!.disabled).toBe(true);
    await release();
    expect(button("Cancel unfinished sales")).toBeUndefined();
    expect(sent).toEqual([["pos_order.cancel", { id: "a" }]]);
  });

  it("offers the sales that are left when one is refused", async () => {
    drafts = ["a", "b", "c"];
    stuck = "b";
    await open();
    await press("Cancel unfinished sales");
    expect(notify.mock.calls).toEqual([["This sale is locked", "error"]]);
    expect(dialog()!.textContent).toContain("R-b (€7.00), R-c (€7.00)");
    expect(dialog()!.textContent).not.toContain("R-a");
    expect(button("Cancel unfinished sales")!.disabled).toBe(false);
    expect(alert()).toBe("");
  });
});

describe("a normal closing", () => {
  it("reads each figure once and shows only placeholders until they are there", async () => {
    hold = true;
    await open();
    expect(dialog()!.querySelector(".skeleton")).not.toBeNull();
    expect(dialog()!.querySelectorAll("input, textarea, .notice")).toHaveLength(0);
    await release();
    expect(figures()).toEqual(ALL);
    expect(alert()).toBe("");
    expect(asked).toEqual(READS);
  });

  it("sends the count with the note that explains the difference, once", async () => {
    await open();
    await type("Cash counted", "120");
    await press("Close register");
    expect(dialog()!.textContent).toContain("Explain the difference before closing.");
    expect(sent).toEqual([]);
    await type("Note", " Change given twice ");
    await press("Close register");
    const body = { id: "s1", closing_cash: 12000, state: "closed", note: "Change given twice" };
    expect(sent).toEqual([["pos_session.update", body]]);
    expect(notify.mock.calls).toEqual([["Register closed", "ok"]]);
  });

  it("leaves the closing to a manager when it needs an approval", async () => {
    closing = () => json({ plan_id: "x1" }, 202);
    await open();
    await type("Cash counted", "125");
    await press("Close register");
    expect(sent).toEqual([
      ["pos_session.update", { id: "s1", closing_cash: 12500, state: "closed" }],
    ]);
    expect(notify.mock.calls).toEqual([["A manager approves the closing.", "info"]]);
    expect(dialog()).toBeNull();
  });

  it("keeps the count and the note when the server refuses", async () => {
    closing = () => json({ error: "Not now" }, 409);
    await open();
    await type("Cash counted", "120");
    await type("Note", "Change given twice");
    await press("Close register");
    expect(notify.mock.calls).toEqual([["Not now", "error"]]);
    expect(field("Cash counted").value).toBe("120");
    expect(field("Note").value).toBe("Change given twice");
    expect(canClose()).toBe(true);
    expect(asked).toEqual(READS);
  });
});
