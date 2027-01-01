// @vitest-environment jsdom
// A box of a record form or of a document line that has the focus stays as it was typed when its
// record changes under it: its own save lands ("45" is stored as 45.00), or someone else saves. A new
// text there would lose the selection, and the next keys would be added to it: "45.00" and "0" is
// 45,000. So these tests look at what is sent, and type as a person does: at the caret, or in the
// place of what is selected. Only the cell of a list follows its row (views/InlineEdit.test.tsx).
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage, setRegion } from "@obop/ui";
import type { FieldDisplay, FieldMeta, ModelMeta, ModuleMeta, Row, ServerFilter } from "./api.ts";
import type { App } from "./Chrome.tsx";
import { DataProvider } from "./data.tsx";
import { PHONE_QUERY } from "./media.ts";
import { ModelPage } from "./ModelPage.tsx";
import type { Route } from "./route.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
Element.prototype.scrollIntoView ??= () => {};

const field = (name: string, extra: Partial<FieldMeta> = {}): FieldMeta => ({
  name,
  kind: "text",
  description: "",
  class: "none",
  personal_data: false,
  required: false,
  ...extra,
});
const model = (name: string, fields: FieldMeta[], extra: Partial<ModelMeta> = {}): ModelMeta => ({
  name,
  description: "",
  can_create: true,
  can_update: true,
  can_delete: true,
  fields: [field("name", { required: true }), ...fields],
  actions: [],
  ui: { title: "{name}" },
  ...extra,
});
const number = (name: string, display: FieldDisplay) =>
  field(name, { kind: "number", ui: { display } });
const amount = field("amount", { kind: "money" });
/** Every box that reads one way and is typed another; the stored value of each is in `values`. */
const boxes = [
  amount,
  number("clock", "time_of_day"),
  number("span", "duration_minutes"),
  number("rate", "percent_bp"),
  number("way", "km_from_m"),
  field("due", { kind: "date" }),
  field("at", { kind: "datetime" }),
];
const values = {
  amount: 10000,
  clock: 540,
  span: 90,
  rate: 1900,
  way: 12000,
  due: "2026-03-10",
  at: "2026-03-10T09:00:00Z",
};
const lead = model("lead", boxes);
const order = model("quote", [], {
  children: [{ model: "quote_line", via: "quote_id", shape: "lines" }],
});
const lineOf = (f: FieldMeta) =>
  model("quote_line", [field("quote_id", { kind: "ref", to: "quote", required: true }), f]);
const job = model("job", [amount], {
  children: [{ model: "stage", via: "job_id", shape: "lines" }],
});
const stage = model("stage", [field("job_id", { kind: "ref", to: "job" })]);
const task = model("task", [field("job_id", { kind: "ref", to: "job" })]);

let tables: Record<string, Row[]>;
/** Every change that was sent, in order. */
let sent: Record<string, unknown>[];
/** Set: the answers to a change wait here until they are let go. */
let held: (() => void)[] | null;
let refuse: string;
let container: HTMLDivElement;
let root: Root;

/** Moves the clock on: it is faked, so that nothing depends on how fast the machine is. */
const wait = (ms: number) =>
  act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });
/** Lets the answers that are there be shown, and the frames that move the focus run. */
const settle = async () => {
  for (let i = 0; i < 5; i++) await wait(20);
};

// The picker loads the form of a new record on first use: here, so that no test waits for it.
beforeAll(() => import("./RecordPanel.tsx"), 60_000);
beforeEach(async () => {
  vi.useFakeTimers({
    toFake: ["setTimeout", "clearTimeout", "requestAnimationFrame", "cancelAnimationFrame"],
  });
  provideCatalogue("en", {});
  await setLanguage("en", false);
  setRegion("en-US");
  localStorage.clear();
  localStorage.setItem("obop-list-edit:task", "true");
  tables = {
    lead: [{ id: "r1", name: "Lead", ...values }],
    quote: [{ id: "q1", name: "Quote" }],
    quote_line: [
      { id: "r1", name: "First", quote_id: "q1", ...values },
      { id: "r2", name: "Second", quote_id: "q1", ...values },
    ],
    task: [{ id: "k1", name: "Task", job_id: "j1" }],
    job: [{ id: "j1", name: "Wall" }],
    stage: [],
  };
  sent = [];
  held = null;
  refuse = "";
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      const [name, verb] = /\/api\/([\w/]+)/.exec(String(url))![1]!.split("/") as [string, string];
      const rows = (tables[name] ??= []);
      const body = JSON.parse(String(init?.body ?? "{}")) as Record<string, unknown>;
      if (verb === "get")
        return Response.json({ value: rows.find((r) => r.id === body.id), denied: [] });
      if (verb !== "create" && verb !== "update") {
        const conds = (body.filter ?? []) as ServerFilter[];
        const hit = rows.filter((r) => conds.every((c) => c.op !== "eq" || r[c.field] === c.value));
        return Response.json({ value: { rows: hit, total: hit.length }, denied: [] });
      }
      sent.push(body);
      const error = refuse;
      if (held) await new Promise<void>((go) => held!.push(go));
      if (error) return Response.json({ error }, { status: 400 });
      const old = tables[name]!.find((r) => r.id === body.id);
      const row = { id: "made", ...old, ...body } as Row;
      tables[name] = old
        ? tables[name]!.map((r) => (r.id === row.id ? row : r))
        : [...tables[name]!, row];
      return Response.json({ value: row, denied: [] });
    }),
  );
  container = document.body.appendChild(document.createElement("div"));
  root = createRoot(container);
});
afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  document.body.replaceChildren();
  setRegion("auto");
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

async function open(m: ModelMeta, id: string, line = lineOf(amount)) {
  const module: ModuleMeta = {
    id: "m",
    name: "M",
    models: [lead, order, line, task, job, stage],
  };
  const app = { id: "m", name: "M", color: "#000000", module } as unknown as App;
  const none = { tab: "", st: "", page: "", section: "", field: "", week: "" };
  const start: Route = { app: "m", model: m.name, view: "list", id, full: id && "1", ...none };
  function Page() {
    const [route, setRoute] = useState(start);
    return <ModelPage app={app} model={m} route={route} go={(r) => setRoute({ ...start, ...r })} />;
  }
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
        <Page />
      </DataProvider>,
    ),
  );
  await settle();
}

const active = () => document.activeElement as HTMLInputElement;
const go = async (el: HTMLElement, select = true) => {
  await act(async () => el.focus());
  if (select) (el as HTMLInputElement).select();
};
/** Types as a person does: in the place of what is selected, or at the caret. */
async function type(text: string) {
  await act(async () => {
    const el = active();
    el.setRangeText(text, el.selectionStart!, el.selectionEnd!, "end");
    el.dispatchEvent(new Event("input", { bubbles: true }));
  });
}
/** Enter also sends the form its box is in, as a browser does when nothing stops it. */
async function press(key: string, more: KeyboardEventInit = {}) {
  await act(async () => {
    const el = active();
    const on = { key, bubbles: true, cancelable: true, ...more };
    if (el.dispatchEvent(new KeyboardEvent("keydown", on)) && key === "Enter")
      el.form?.requestSubmit();
  });
  await settle();
}
const answer = async () => {
  const waiting = held!;
  held = null;
  await act(async () => waiting.forEach((done) => done()));
  await settle();
};
let minutes = 0;
/** Someone else changes the record, and the person comes back to the window a while later. */
const elsewhere = async (table: string, id: string, change: Partial<Row>) => {
  tables[table] = tables[table]!.map((r) => (r.id === id ? { ...r, ...change } : r));
  const later = Date.now() + 60_000 * ++minutes;
  const now = vi.spyOn(Date, "now").mockReturnValue(later);
  await act(async () => dispatchEvent(new Event("focus")));
  now.mockRestore();
  await settle();
};
const inForm = (name: string) =>
  container.querySelector<HTMLInputElement>(`.fields [id$="-${name}"]`)!;
const inLine = (name: string, id = "r1") =>
  document.getElementById(`ln-quote_line-${id}-${name}`) as HTMLInputElement;
const ctrlS = () => press("s", { ctrlKey: true });

/** What is typed, saved, and typed on; then both values as they are sent. */
const typedOn: [string, string, string, unknown, unknown][] = [
  ["amount", "45", "0", 4500, 45000],
  ["clock", "1", "0", 60, 600],
  ["span", "1", "5", 1, 15],
  ["rate", "1", "9.5", 100, 1950],
  ["way", "1.50", "5", 1500, 1505],
  ["due", "4/5/2026", "0", "2026-04-05", null],
  ["at", "2026-04-05 9:30", "", "2026-04-05T09:30:00.000000Z", null],
];

describe("a box of a record form that keeps the focus while it is saved", () => {
  it.each([
    ["Enter", () => press("Enter")],
    ["Ctrl+S", ctrlS],
  ])("goes on with what was typed when it is saved with %s", async (_, save) => {
    await open(lead, "r1");
    await go(inForm("amount"));
    await type("45");
    await save();
    expect(active()).toBe(inForm("amount"));
    expect(active().value).toBe("45");
    await type("0");
    await save();
    expect(sent).toEqual([
      { id: "r1", amount: 4500 },
      { id: "r1", amount: 45000 },
    ]);
  });

  it.each(typedOn)("does so in every box that writes it another way: %s", async (...k) => {
    const [name, first, more, one, two] = k;
    await open(lead, "r1");
    await go(inForm(name));
    await type(first);
    held = [];
    await ctrlS();
    active().select();
    await answer();
    // Still as it was typed, and still selected.
    expect([active().value, active().selectionStart]).toEqual([first, 0]);
    active().setSelectionRange(first.length, first.length);
    await type(more);
    await ctrlS();
    expect(sent[0]).toEqual({ id: "r1", [name]: one });
    if (two !== null) expect(sent[1]).toEqual({ id: "r1", [name]: two });
  });

  it("keeps what is typed before the answer, and after a refusal", async () => {
    await open(lead, "r1");
    await go(inForm("amount"));
    await type("9");
    held = [];
    refuse = "The period is closed";
    await ctrlS();
    await type("5");
    await answer();
    refuse = "";
    expect(active().value).toBe("95");
    await ctrlS();
    await type("0");
    await ctrlS();
    expect(sent.map((x) => x.amount)).toEqual([900, 9500, 95000]);
  });

  it("does so in the German format", async () => {
    setRegion("de-DE");
    await open(lead, "r1");
    await go(inForm("amount"));
    await type("45,5");
    await press("Enter");
    await type("0");
    await press("Enter");
    // The same amount: nothing to send.
    expect(active().value).toBe("45,50");
    active().select();
    await type("1.234,5");
    await press("Enter");
    await type("6");
    await press("Enter");
    expect(sent.map((x) => x.amount)).toEqual([4550, 123450, 123456]);
  });

  it("replaces what is selected after someone else's change", async () => {
    await open(lead, "r1");
    await go(inForm("amount"));
    await elsewhere("lead", "r1", { amount: 22200 });
    await type("7");
    await press("Enter");
    expect(sent).toEqual([{ id: "r1", amount: 700 }]);
  });
});

describe("a box of a document line that has the focus", () => {
  // A date and time is typed in the sheet of a line, not in the table.
  const inTable = typedOn.filter(([name]) => name !== "at");
  it.each(inTable)("stays as it was typed when its save lands: %s", async (...k) => {
    const [name, first, , one] = k;
    await open(order, "q1", lineOf(boxes.find((f) => f.name === name)!));
    await go(inLine(name));
    await type(first);
    // The line is left, which saves it, and the person comes back before the answer.
    held = [];
    await go(inLine("name", "r2"));
    expect(sent).toEqual([{ id: "r1", [name]: one }]);
    await go(inLine(name));
    const text = active().value;
    await answer();
    expect([active().value, active().selectionStart, active().selectionEnd]).toEqual([
      text,
      0,
      text.length,
    ]);
  });

  it("replaces the selected price, so that the amount typed next is the one sent", async () => {
    await open(order, "q1");
    await go(inLine("amount"));
    await type("45");
    held = [];
    await go(inLine("name", "r2"));
    await go(inLine("amount"));
    await answer();
    await type("4");
    await go(inLine("name", "r2"));
    await settle();
    expect(sent.map((x) => x.amount)).toEqual([4500, 400]);
  });

  it("goes on with what was typed when it is saved with Ctrl+S", async () => {
    await open(order, "q1");
    await go(inLine("amount"));
    await type("9");
    await ctrlS();
    await type("5");
    await ctrlS();
    expect(sent.map((x) => x.amount)).toEqual([900, 9500]);
  });

  it("replaces the selected price after someone else's change", async () => {
    await open(order, "q1");
    await go(inLine("amount"));
    await elsewhere("quote_line", "r1", { amount: 22200 });
    await type("7");
    await go(inLine("name", "r2"));
    await settle();
    expect(sent).toEqual([{ id: "r1", amount: 700 }]);
  });

  it("does so in the sheet of a line on a phone", async () => {
    const real = window.matchMedia;
    window.matchMedia = ((q: string) => ({
      matches: q === PHONE_QUERY,
      addEventListener: () => {},
      removeEventListener: () => {},
    })) as unknown as typeof window.matchMedia;
    try {
      await open(order, "q1");
      await act(async () => container.querySelector<HTMLElement>(".lines-cards button")!.click());
      await settle();
      const price = document.querySelector<HTMLInputElement>('.lines-sheet [id$="-amount"]')!;
      await go(price);
      await elsewhere("quote_line", "r1", { amount: 22200 });
      await type("7");
      await press("Enter");
      expect(sent).toEqual([{ id: "r1", amount: 700 }]);
    } finally {
      window.matchMedia = real;
    }
  });
});

it("a box of the form of a new record is one of a form, also over the cell of a list", async () => {
  await open(task, "");
  const cell = container.querySelector<HTMLElement>('td[data-f="job_id"]')!;
  await act(async () => cell.click());
  await settle();
  const create = [...document.querySelectorAll<HTMLElement>('.rp-pop [role="option"]')].at(-1)!;
  await act(async () => {
    create.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, cancelable: true }));
  });
  await settle();
  const form = () => document.querySelector<HTMLElement>(".rp-stack")!;
  const box = (name: string) => form().querySelector<HTMLInputElement>(`[id$="-${name}"]`)!;
  await go(box("name"));
  await type("Roof");
  // "Add a line" saves the new record and keeps its form open, which then shows a stored record.
  const add = [...form().querySelectorAll("button")].find((b) => b.textContent === "Add a line")!;
  await act(async () => add.click());
  await settle();
  expect(sent).toEqual([{ name: "Roof" }]);
  await go(box("amount"));
  await elsewhere("job", "made", { amount: 22200 });
  await type("7");
  await ctrlS();
  expect(sent[1]).toEqual({ id: "made", amount: 700 });
});
