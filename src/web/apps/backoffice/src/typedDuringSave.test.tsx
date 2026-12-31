// @vitest-environment jsdom
// What is typed in a record form while its save is on the way. The save takes along what it was
// started with; the rest stays in the form, counts as not saved, and goes with the next save. So
// these tests look at what is sent, and how often, and not only at what the boxes show.
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage, setRegion } from "@obop/ui";
import {
  markActionOnly,
  type FieldMeta,
  type ModelMeta,
  type ModuleMeta,
  type Row,
  type ServerFilter,
} from "./api.ts";
import type { App } from "./Chrome.tsx";
import { DataProvider } from "./data.tsx";
import { registerRecordExtension } from "./extensions.ts";
import { ModelPage } from "./ModelPage.tsx";
import { RecordPanel } from "./RecordPanel.tsx";
import { nav, useRoute } from "./route.ts";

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

/** Each kind of field: what is stored, what is typed first and then, and both as they are sent. */
const kinds: [FieldMeta, unknown, string, string, unknown, unknown][] = [
  [field("note"), "one", "two", "three", "two", "three"],
  [field("story", { kind: "longtext" }), "one", "two", "three", "two", "three"],
  [field("amount", { kind: "money" }), 10000, "45", "450", 4500, 45000],
  [field("count", { kind: "number" }), 1, "5", "50", 5, 50],
  [
    field("size", { kind: "decimal", scale: 2, precision: 9 }),
    "1.00",
    "2.5",
    "2.55",
    "2.50",
    "2.55",
  ],
  [field("rate", { kind: "number", ui: { display: "percent" } }), 10, "2", "20", 2, 20],
  [field("span", { kind: "number", ui: { display: "duration_minutes" } }), 90, "1", "15", 1, 15],
  [field("clock", { kind: "number", ui: { display: "time_of_day" } }), 540, "1", "10", 60, 600],
  [
    field("due", { kind: "date" }),
    "2026-03-10",
    "4/5/2026",
    "4/6/2026",
    "2026-04-05",
    "2026-04-06",
  ],
  [
    field("at", { kind: "datetime" }),
    "2026-03-10T09:00:00Z",
    "2026-04-05 9:30",
    "2026-04-05 9:35",
    "2026-04-05T09:30:00.000000Z",
    "2026-04-05T09:35:00.000000Z",
  ],
  [
    field("level", { kind: "select", options: ["low", "mid", "top"] }),
    "low",
    "mid",
    "top",
    "mid",
    "top",
  ],
  [field("ready", { kind: "bool" }), false, "", "", true, false],
  [field("currency"), "EUR", "USD", "GBP", "USD", "GBP"],
  [field("owner_id", { kind: "ref", to: "person" }), "p1", "Beta", "Gamma", "p2", "p3"],
];
const stored = Object.fromEntries(kinds.map(([f, value]) => [f.name, value]));
const person = model("person", []);
const lead = model("lead", [...kinds.map(([f]) => f), field("memo")], {
  actions: [{ id: "lead.ping", description: "Ping", needs_approval: false }],
});
const order = model("quote", [field("memo")], {
  children: [{ model: "quote_line", via: "quote_id", shape: "lines" }],
});
const line = model("quote_line", [
  field("quote_id", { kind: "ref", to: "quote", required: true }),
  field("quantity", { kind: "number", required: true }),
]);
// Once it is closed, only its memo can be changed.
const closes = { ui: { readonly_when: 'state == "closed"' } };
const visit = model(
  "visit",
  [
    field("state"),
    field("memo"),
    field("note", closes),
    field("owner_id", { kind: "ref", to: "person", ...closes }),
  ],
  { actions: [{ id: "visit.ping", description: "Ping", needs_approval: false }] },
);
const module: ModuleMeta = { id: "m", name: "M", models: [lead, order, line, person, visit] };
const app = { id: "m", name: "M", color: "#000000", module } as unknown as App;
let question: string | null = null;
registerRecordExtension("lead", { confirmSave: [() => question] });

let tables: Record<string, Row[]>;
/** Every change that was sent, in order, as "command" and what it held. */
let sent: [string, Record<string, unknown>][];
/** Set: the answers to a change wait here until they are let go. */
let held: (() => void)[] | null;
/** Set: reading waits, so the form goes on with the record as it was. */
let unread: (() => void)[] | null;
let refuse: string;
/** Set: what the server makes of a record that it stores, and what it answers then. */
let keeps: ((row: Row) => Row) | null;
let answers: ((row: Row) => unknown) | null;
let said: string[];
/** What was asked before leaving, and what the person answers. */
let asked: string[];
let reply: boolean | "save" | Promise<boolean>;
let container: HTMLDivElement;
let root: Root;

/** Moves the clock on: it is faked, so that nothing depends on how fast the machine is. */
const settle = async () => {
  for (let i = 0; i < 5; i++)
    await act(async () => {
      await vi.advanceTimersByTimeAsync(20);
    });
};

beforeEach(async () => {
  vi.useFakeTimers({
    toFake: ["setTimeout", "clearTimeout", "requestAnimationFrame", "cancelAnimationFrame"],
  });
  provideCatalogue("en", {});
  await setLanguage("en", false);
  setRegion("en-US");
  localStorage.clear();
  markActionOnly([module]);
  tables = {
    lead: [{ id: "r1", name: "Lead", memo: "", ...stored }],
    person: ["Alpha", "Beta", "Gamma"].map((name, i) => ({ id: `p${i + 1}`, name })),
    quote: [{ id: "q1", name: "Quote", memo: "" }],
    quote_line: [{ id: "l1", name: "Nail", quote_id: "q1", quantity: 3 }],
    visit: [{ id: "v1", name: "Visit", state: "open", memo: "", note: "", owner_id: "p1" }],
  };
  sent = [];
  held = unread = question = keeps = answers = null;
  refuse = "";
  said = [];
  asked = [];
  reply = false;
  nav.ask = async (message) => {
    asked.push(message);
    return reply;
  };
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      const [name, verb] = /\/api\/([\w/]+)/.exec(String(url))![1]!.split("/") as [string, string];
      const rows = (tables[name] ??= []);
      const body = JSON.parse(String(init?.body ?? "{}")) as Record<string, unknown>;
      if (/^(get|list|search)$/.test(verb)) {
        if (unread) await new Promise<void>((go) => unread!.push(go));
        if (verb === "get") {
          const value = rows.find((r) => r.id === body.id);
          if (!value) return Response.json({ error: "no such record" }, { status: 400 });
          return Response.json({ value, denied: [] });
        }
        const conds = (body.filter ?? []) as ServerFilter[];
        const hit = rows.filter((r) => conds.every((c) => c.op !== "eq" || r[c.field] === c.value));
        return Response.json({ value: { rows: hit, total: hit.length }, denied: [] });
      }
      sent.push([`${name}.${verb}`, body]);
      // A form that sends without end would keep the test from ending.
      if (sent.length >= 30) return new Promise<Response>(() => {});
      const error = refuse;
      const old = rows.find((r) => r.id === body.id);
      const next = { ...old, ...body, id: old?.id ?? `made${rows.length}` } as Row;
      const row = keeps?.(next) ?? next;
      if (!error && verb !== "bulk_create")
        tables[name] = old ? rows.map((r) => (r === old ? row : r)) : [...rows, row];
      if (held) await new Promise<void>((go) => held!.push(go));
      if (error) return Response.json({ error }, { status: 400 });
      const value = verb === "bulk_create" ? {} : (answers?.(row) ?? row);
      return Response.json({ value, denied: [] });
    }),
  );
  container = document.body.appendChild(document.createElement("div"));
  root = createRoot(container);
});
afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  document.body.replaceChildren();
  nav.ask = null;
  history.replaceState(null, "", "#/");
  setRegion("auto");
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

async function draw(page: ReactNode) {
  await act(async () =>
    root.render(
      <DataProvider
        token="t"
        modules={[module]}
        apps={[app]}
        notify={(text) => said.push(text)}
        confirm={async () => true}
        linkFor={() => null}
      >
        {page}
      </DataProvider>,
    ),
  );
  await settle();
}
async function open(m: ModelMeta, id: string) {
  history.replaceState(null, "", `#/m/${m.name}?view=list&id=${id}&full=1`);
  function Page() {
    const [route, go] = useRoute();
    return <ModelPage app={app} model={m} route={route} go={go} />;
  }
  await draw(<Page />);
}

const box = (name: string) =>
  container.querySelector<HTMLInputElement>(`.record .fields [id$="-${name}"]`)!;
/** Puts `text` in the place of what the box holds. A switch is pressed, a name is picked. */
async function type(name: string, text: string) {
  const el = box(name);
  await act(async () => el.focus());
  if (el.type === "checkbox") return act(async () => el.click());
  await act(async () => {
    const proto = Object.getPrototypeOf(el) as object;
    Object.getOwnPropertyDescriptor(proto, "value")!.set!.call(el, text);
    el.dispatchEvent(new Event(el.tagName === "SELECT" ? "change" : "input", { bubbles: true }));
  });
  if (el.getAttribute("role") !== "combobox" || text === "Nobody") return;
  await act(async () => {
    const hit = [...document.querySelectorAll('.rp-pop [role="option"]')].find((o) =>
      o.textContent!.includes(text),
    )!;
    hit.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, cancelable: true }));
  });
}
async function press(key: string, more: KeyboardEventInit = {}) {
  await act(async () => {
    const on = { key, bubbles: true, cancelable: true, ...more };
    document.activeElement!.dispatchEvent(new KeyboardEvent("keydown", on));
  });
  await settle();
}
const ctrlS = () => press("s", { ctrlKey: true });
/** Lets the answers go that wait now; `more`: the ones after them wait again. */
const answer = async (more = false) => {
  const waiting = held!;
  held = more ? [] : null;
  await act(async () => waiting.forEach((done) => done()));
  await settle();
};
const button = (text: string) =>
  [...container.querySelectorAll<HTMLButtonElement>(".record button")].find(
    (b) => b.textContent!.trim() === text,
  )!;
const click = async (text: string) => {
  await act(async () => button(text).click());
  await settle();
};
const update = (values: object, id = "r1") => ["lead.update", { id, ...values }];
const onPage = () => location.hash.includes("id=r1");

/** Save a change of the memo or of `name` itself, with the answer still to come. */
async function saving(name = "memo", text = "called") {
  await open(lead, "r1");
  await type(name, text);
  held = [];
  await ctrlS();
}

describe("typed while the save is on the way", () => {
  it.each(
    kinds.map((k) => [k[0].name, ...k.slice(2)] as [string, string, string, unknown, unknown]),
  )(
    "%s, in the box that is being saved, stays and is sent next",
    async (name, first, then, one, two) => {
      await saving(name, first);
      await type(name, then);
      await answer();
      expect(sent).toEqual([update({ [name]: one })]);
      expect(button("Save").disabled).toBe(false);
      await ctrlS();
      expect(sent.slice(1)).toEqual([update({ [name]: two })]);
      expect(button("Save").disabled).toBe(true);
    },
  );

  it.each(kinds.map((k) => [k[0].name, k[2], k[4]] as [string, string, unknown]))(
    "%s, in another box, stays and is sent next, alone",
    async (name, text, value) => {
      await saving();
      await type(name, text);
      await answer();
      expect(button("Save").disabled).toBe(false);
      await ctrlS();
      expect(sent).toEqual([update({ memo: "called" }), update({ [name]: value })]);
    },
  );

  it.each(kinds.map((k) => [k[0].name, k[2], k[4]] as [string, string, unknown]))(
    "%s goes with what a refused save held",
    async (name, text, value) => {
      await open(lead, "r1");
      await type("memo", "called");
      held = [];
      refuse = "lead.memo is too short";
      await ctrlS();
      refuse = "";
      await type(name, text);
      await answer();
      expect(container.querySelector(".record")!.textContent).toContain("is too short");
      await ctrlS();
      expect(sent[1]).toEqual(update({ memo: "called", [name]: value }));
      expect(sent).toHaveLength(2);
    },
  );

  it("is no change when the box holds again what was sent", async () => {
    await saving("note", "two");
    await type("note", "two more");
    await type("note", "two");
    await answer();
    expect(button("Save").disabled).toBe(true);
    await ctrlS();
    expect(sent).toHaveLength(1);
  });

  it("is a change when the box holds again what was stored before", async () => {
    await saving("note", "two");
    await type("note", "one");
    await answer();
    expect([box("note").value, button("Save").disabled]).toEqual(["one", false]);
    await ctrlS();
    expect(sent).toEqual([update({ note: "two" }), update({ note: "one" })]);
  });

  it.each<[string, typeof answers]>([
    ["what was stored", null],
    ["what was sent, when the answer lacks it", ({ id }) => ({ id })],
  ])("is compared with %s, also before the record is read again", async (_what, lacks) => {
    answers = lacks;
    await saving("note", "two");
    await type("note", "one");
    unread = [];
    await ctrlS();
    // The list and the record are read after a save; until then the form had only the old one.
    await answer();
    for (let i = 0; i < 5; i++) {
      const reads: (() => void)[] = unread.splice(0, 1);
      await act(async () => reads.forEach((go) => go()));
      await settle();
    }
    expect(sent).toEqual([update({ note: "two" }), update({ note: "one" })]);
    expect(box("note").value).toBe("one");
  });

  it("keeps a name that was typed and not picked", async () => {
    await saving();
    await type("owner_id", "Nobody");
    await act(async () => box("note").focus());
    await press("Tab");
    await answer();
    await press("Escape");
    expect([box("owner_id").value, asked.length, onPage()]).toEqual(["Nobody", 1, true]);
  });

  it("keeps what was typed while the form asked whether to save", async () => {
    await open(lead, "r1");
    await type("note", "two");
    question = "Sure?";
    let yes = () => {};
    reply = new Promise<boolean>((done) => (yes = () => done(true)));
    await ctrlS();
    await type("note", "three");
    await act(async () => yes());
    await settle();
    expect(sent).toEqual([update({ note: "two" })]);
    question = null;
    await ctrlS();
    expect(sent[1]).toEqual(update({ note: "three" }));
  });
});

describe("leaving while the save is on the way", () => {
  it("asks about what was typed since, once the save is answered", async () => {
    await saving("note", "two");
    await type("note", "three");
    await press("Escape");
    expect(asked).toEqual([]);
    await answer();
    expect([asked.length, onPage(), box("note").value]).toEqual([1, true, "three"]);
  });

  it("saves that too when the person says so, and goes", async () => {
    await saving("note", "two");
    await type("note", "three");
    await press("Escape");
    reply = "save";
    await answer();
    expect(sent).toEqual([update({ note: "two" }), update({ note: "three" })]);
    expect(onPage()).toBe(false);
  });

  it("asks nothing after a save that took everything", async () => {
    await saving("note", "two");
    await press("Escape");
    await answer();
    expect([asked.length, sent.length, onPage()]).toEqual([0, 1, false]);
  });

  it("saves what is typed during the save of the question", async () => {
    await open(lead, "r1");
    await type("note", "two");
    held = [];
    reply = "save";
    await press("Escape");
    await type("note", "three");
    await answer();
    expect(sent).toEqual([update({ note: "two" }), update({ note: "three" })]);
    expect(onPage()).toBe(false);
  });

  it("asks when the tab is closed after the answer", async () => {
    const closing = () => !dispatchEvent(new Event("beforeunload", { cancelable: true }));
    await saving("note", "two");
    await type("note", "three");
    await answer();
    expect(closing()).toBe(true);
    await ctrlS();
    expect(closing()).toBe(false);
  });
});

describe("saving again while the save is on the way", () => {
  it("sends the second after the first is answered, with the text as it is then", async () => {
    await saving("note", "a");
    for (const text of ["ab", "abc", "abcd"]) {
      await type("note", text);
      await ctrlS();
    }
    expect(sent).toEqual([update({ note: "a" })]);
    await answer();
    expect(sent).toEqual([update({ note: "a" }), update({ note: "abcd" })]);
    expect(button("Save").disabled).toBe(true);
  });

  it("sends nothing again when nothing was typed since", async () => {
    await saving("note", "two");
    await ctrlS();
    await ctrlS();
    await answer();
    expect([sent.length, said]).toEqual([1, ["Saved"]]);
  });

  it("does not repeat a refused save, but sends what was changed since", async () => {
    await open(lead, "r1");
    await type("note", "two");
    held = [];
    refuse = "The period is closed";
    await ctrlS();
    await ctrlS();
    await answer();
    expect([sent.length, said]).toEqual([1, ["The period is closed"]]);
    held = [];
    await ctrlS();
    refuse = "";
    await type("note", "three");
    await ctrlS();
    await answer();
    expect(sent.slice(1)).toEqual([update({ note: "two" }), update({ note: "three" })]);
  });
});

it("an action runs once what was typed during its save is saved too", async () => {
  await open(lead, "r1");
  await type("note", "two");
  held = [];
  await click("Ping");
  await type("note", "three");
  await answer();
  expect(sent).toEqual([
    update({ note: "two" }),
    update({ note: "three" }),
    ["lead.ping", { id: "r1" }],
  ]);
});

describe("typed while a new record is being made", () => {
  const making = async () => {
    await open(lead, "new");
    await type("name", "Roof");
    held = [];
    await ctrlS();
  };

  it.each(kinds.map((k) => [k[0].name, k[2], k[4]] as [string, string, unknown]))(
    "%s is saved in that record",
    async (name, text, value) => {
      await making();
      await type(name, text);
      // Another Create makes no second record.
      await ctrlS();
      await answer();
      expect(sent.map(([command]) => command)).toEqual(["lead.create", "lead.update"]);
      expect(sent[1]).toEqual(update({ [name]: value }, "made1"));
      expect(location.hash).toContain("id=made1");
      expect(asked).toEqual([]);
    },
  );

  it("is saved before the person leaves, with what is typed during that save", async () => {
    await making();
    await type("name", "Roof 2");
    await press("Escape");
    await answer(true);
    await type("note", "tiles");
    await answer();
    expect(sent.slice(1)).toEqual([
      update({ name: "Roof 2" }, "made1"),
      update({ note: "tiles" }, "made1"),
    ]);
    expect([location.hash.includes("id="), asked]).toEqual([false, []]);
  });

  it("is said when it cannot be saved", async () => {
    await making();
    await type("amount", "4x");
    await answer();
    expect(sent).toHaveLength(1);
    expect(said).toEqual(["Lead created", "Amount must be an amount like 12.50"]);
  });

  it("is said when the server refuses it", async () => {
    await making();
    await type("note", "two");
    refuse = "The period is closed";
    await answer();
    expect(sent).toHaveLength(2);
    expect(said).toEqual(["Lead created", "The period is closed"]);
  });

  it("sends one request when nothing is typed", async () => {
    await open(lead, "new");
    await type("name", "Roof");
    for (const [f, , text] of kinds) await type(f.name, text);
    await ctrlS();
    const values = Object.fromEntries(kinds.map((k) => [k[0].name, k[4]]));
    expect(sent).toEqual([["lead.create", { name: "Roof", ...values }]]);
  });

  it("makes no second record while the form waits for the one it made", async () => {
    const same = { model: lead, fields: lead.fields, withheld: [], title: "Lead" };
    await draw(
      <RecordPanel
        {...same}
        row={null}
        defaults={{ name: "Roof" }}
        onClose={() => {}}
        onSaved={() => {}}
      />,
    );
    await ctrlS();
    await ctrlS();
    expect(sent.map(([command]) => command)).toEqual(["lead.create"]);
  });

  it("goes with a copy after its lines", async () => {
    await open(order, "q1");
    await act(async () =>
      container.querySelector<HTMLElement>('.record [aria-label="More actions"]')!.click(),
    );
    await act(async () =>
      [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')]
        .find((x) => x.textContent!.includes("Duplicate"))!
        .click(),
    );
    await settle();
    held = [];
    await ctrlS();
    await answer(true);
    await type("memo", "second");
    await answer();
    expect(sent.map(([command]) => command)).toEqual([
      "quote.create",
      "quote_line.bulk_create",
      "quote.update",
    ]);
    expect(sent[2]![1]).toEqual({ id: "made1", memo: "second" });
  });
});

/** Back in the window after a while: the page reads again what it shows. */
async function comeBack() {
  const now = vi.spyOn(Date, "now").mockReturnValue(Date.now() + 3_600_000);
  await act(async () => void dispatchEvent(new Event("focus")));
  await settle();
  now.mockRestore();
}

/** Each way in which a form goes while its save is on the way. */
const ways: [string, () => Promise<void>][] = [
  // Signing out, a screen that failed to draw, an app that was removed.
  ["the page is taken away", () => draw(<p>elsewhere</p>)],
  [
    "the record is hidden from the person",
    async () => {
      const { lead: rows } = tables;
      tables.lead = [];
      await comeBack();
      tables.lead = rows!;
    },
  ],
];

describe.each(ways)("%s while the save is on the way", (_way, goes) => {
  const taken = async () => {
    await goes();
    expect(container.querySelector(".record")).toBeNull();
  };

  it("an action saves once, and runs", async () => {
    await open(lead, "r1");
    await type("memo", "called");
    held = [];
    await click("Ping");
    await taken();
    await answer();
    expect(sent).toEqual([update({ memo: "called" }), ["lead.ping", { id: "r1" }]]);
  });

  it("a text that was changed and put back is not sent again", async () => {
    await open(lead, "r1");
    await type("memo", "called");
    held = [];
    await click("Ping");
    await type("memo", "called back");
    await type("memo", "called");
    await taken();
    await answer();
    expect(sent).toEqual([update({ memo: "called" }), ["lead.ping", { id: "r1" }]]);
  });

  it("an action saves once more what was typed since, and runs", async () => {
    await open(lead, "r1");
    await type("memo", "called");
    held = [];
    await click("Ping");
    await type("memo", "called back");
    await taken();
    await answer();
    expect(sent).toEqual([
      update({ memo: "called" }),
      update({ memo: "called back" }),
      ["lead.ping", { id: "r1" }],
    ]);
  });

  it("an action does not run after a refused save", async () => {
    await open(lead, "r1");
    await type("memo", "called");
    held = [];
    refuse = "There is no such record";
    await click("Ping");
    await taken();
    await answer();
    expect(sent).toEqual([update({ memo: "called" })]);
  });

  it("saving on the way out saves once, and goes", async () => {
    await open(lead, "r1");
    await type("memo", "called");
    held = [];
    const out = nav.save!();
    await settle();
    await taken();
    await answer();
    expect(sent).toEqual([update({ memo: "called" })]);
    expect(await out).toBe(true);
  });

  it("Ctrl+S pressed again sends nothing when nothing was typed since", async () => {
    await saving();
    await ctrlS();
    await ctrlS();
    await taken();
    await answer();
    expect(sent).toEqual([update({ memo: "called" })]);
  });

  it("Ctrl+S pressed again sends once what was typed since", async () => {
    await saving();
    await type("memo", "called back");
    await ctrlS();
    await ctrlS();
    await taken();
    await answer();
    expect(sent).toEqual([update({ memo: "called" }), update({ memo: "called back" })]);
  });
});

it("a new record is made once, and saved once, when its form is taken away", async () => {
  await open(lead, "new");
  await type("name", "Roof");
  held = [];
  const out = nav.save!();
  await settle();
  await type("note", "tiles");
  await draw(<p>elsewhere</p>);
  await answer();
  expect(await out).toBe(true);
  expect(sent).toEqual([
    ["lead.create", { name: "Roof", currency: "EUR" }],
    update({ note: "tiles" }, "made1"),
  ]);
});

describe("a save ends whatever the server answers", () => {
  it.each<[string, () => void]>([
    ["it stores something else", () => (keeps = (row) => ({ ...row, memo: "CHANGED" }))],
    ["it stores nothing", () => (keeps = (row) => ({ ...row, memo: "" }))],
    ["its answer lacks the row", () => (answers = () => ({}))],
    ["its answer lacks what was sent", () => (answers = ({ id }) => ({ id }))],
  ])("%s", async (_what, set) => {
    set();
    await open(lead, "r1");
    await type("memo", "called");
    await click("Ping");
    expect(sent).toEqual([update({ memo: "called" }), ["lead.ping", { id: "r1" }]]);
    expect(button("Save").disabled).toBe(true);
    await type("memo", "again");
    expect(await act(async () => nav.save!())).toBe(true);
    expect(sent.slice(2)).toEqual([update({ memo: "again" })]);
  });

  it("the record can no longer be changed where something was typed since", async () => {
    keeps = (row) => ({ ...row, state: "closed" });
    await open(visit, "v1");
    await type("memo", "called");
    held = [];
    await click("Ping");
    await type("note", "late");
    await answer();
    expect(sent).toEqual([
      ["visit.update", { id: "v1", memo: "called" }],
      ["visit.ping", { id: "v1" }],
    ]);
  });

  it("Ctrl+S during the save sends nothing for a field that can no longer be changed", async () => {
    keeps = (row) => ({ ...row, state: "closed" });
    await open(visit, "v1");
    await type("memo", "called");
    held = [];
    await ctrlS();
    await type("note", "late");
    await ctrlS();
    await answer();
    expect(sent).toEqual([["visit.update", { id: "v1", memo: "called" }]]);
    // What was typed is not saved, so leaving asks about it.
    expect(nav.dirty!()).toBe(true);
  });

  it("a name that was typed and not picked is in a field that can no longer be changed", async () => {
    keeps = (row) => ({ ...row, state: "closed" });
    await open(visit, "v1");
    await type("memo", "called");
    held = [];
    let out: boolean | undefined;
    void nav.save!().then((v) => (out = v));
    await settle();
    await type("owner_id", "Nobody");
    await act(async () => box("memo").focus());
    await answer();
    expect(sent).toEqual([["visit.update", { id: "v1", memo: "called" }]]);
    // It is not saved, so the person stays, and is told.
    expect(out).toBe(false);
    expect(said.at(-1)).toBe("You have unsaved changes. Save or discard them first.");
  });
});

it("a name typed before its field was locked does not keep a save going", async () => {
  await open(visit, "v1");
  await type("owner_id", "Nobody");
  await type("memo", "called");
  tables.visit = tables.visit!.map((row) => ({ ...row, state: "closed" }));
  await comeBack();
  await click("Ping");
  expect(sent).toEqual([
    ["visit.update", { id: "v1", memo: "called" }],
    ["visit.ping", { id: "v1" }],
  ]);
});

describe("while somebody types on without a pause", () => {
  /** Types on during each save, for as long as there is one that waits. */
  const typeOn = async (name = "note") => {
    let n = 0;
    for (; n < 25 && held!.length; n++) {
      await type(name, `text ${n}`);
      await answer(true);
    }
    return n;
  };

  it("an action runs after two saves, and the rest stays in the form", async () => {
    await open(lead, "r1");
    await type("note", "two");
    held = [];
    await click("Ping");
    await typeOn();
    expect(sent.map(([, body]) => body.note)).toEqual(["two", "text 0", undefined]);
    expect(sent[2]).toEqual(["lead.ping", { id: "r1" }]);
    expect(button("Save").disabled).toBe(false);
  });

  it("the person stays after two saves, and is told", async () => {
    await open(lead, "r1");
    await type("note", "two");
    held = [];
    reply = "save";
    await press("Escape");
    await typeOn();
    expect(sent).toEqual([update({ note: "two" }), update({ note: "text 0" })]);
    expect([onPage(), box("note").value]).toEqual([true, "text 1"]);
    expect(said.at(-1)).toBe("You have unsaved changes. Save or discard them first.");
  });

  it("a new record is saved a few times, and what is left is said", async () => {
    await open(lead, "new");
    await type("name", "Roof");
    held = [];
    await ctrlS();
    await typeOn();
    expect(sent.map(([command]) => command)).toEqual([
      "lead.create",
      ...Array.from({ length: 5 }, () => "lead.update"),
    ]);
    expect(new Set(sent.map(([, body]) => body.note)).size).toBe(6);
    expect(said.at(-1)).toBe("Your changes are not saved yet.");
    expect(location.hash).toContain("id=made1");
  });
});

it("an amount that was not typed goes with a currency chosen while the record is made", async () => {
  const same = { model: lead, fields: lead.fields, withheld: [], title: "Lead" };
  await draw(
    <RecordPanel
      {...same}
      row={null}
      defaults={{ name: "Roof", amount: 5000, currency: "EUR" }}
      onClose={() => {}}
      onSaved={() => {}}
    />,
  );
  held = [];
  await ctrlS();
  await type("currency", "JPY");
  await answer();
  // The box shows 50, which is 5000 in cents and 50 in yen.
  expect(sent).toEqual([
    ["lead.create", { name: "Roof", amount: 5000, currency: "EUR" }],
    update({ amount: 50, currency: "JPY" }, "made1"),
  ]);
});

it("Discard while a new record is being made changes nothing in that record", async () => {
  await open(lead, "new");
  await type("name", "Roof");
  await type("note", "tiles");
  held = [];
  await ctrlS();
  await click("Discard");
  await answer();
  expect(sent.map(([command]) => command)).toEqual(["lead.create"]);
});
