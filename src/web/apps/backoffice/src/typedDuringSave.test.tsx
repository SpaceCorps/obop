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
const person = model("person", [field("code", { kind: "number" })]);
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
/** Its picker makes a quote, which has lines. */
const task = model("task", [field("quote_id", { kind: "ref", to: "quote" })]);
/** A deal's contact is made in its picker, and that one's company in the picker of the contact. */
const company = model("company", []);
const contact = model("contact", [field("company_id", { kind: "ref", to: "company" })]);
const deal = model(
  "deal",
  [
    field("memo"),
    field("story", { kind: "longtext", ui: { display: "markdown" } }),
    field("contact_id", { kind: "ref", to: "contact" }),
  ],
  { children: [{ model: "deal_line", via: "deal_id", shape: "lines" }] },
);
const dealLine = model("deal_line", [
  field("deal_id", { kind: "ref", to: "deal", required: true }),
  field("quantity", { kind: "number", required: true }),
]);
/** Its fields are in groups, which fold when they are empty. */
const site = model(
  "site",
  [
    field("memo"),
    field("city"),
    field("owner_id", { kind: "ref", to: "person" }),
    field("plan", { kind: "file", model: "site" }),
  ],
  {
    ui: {
      title: "{name}",
      section: [
        { label: "Main", fields: ["name", "memo"] },
        { label: "Place", fields: ["city"] },
        { label: "Who", fields: ["owner_id"] },
        { label: "Plan", fields: ["plan"] },
      ],
    },
  },
);
const models = [lead, order, line, person, visit, task, deal, dealLine, contact, company, site];
const module: ModuleMeta = { id: "m", name: "M", models };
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
/** Set: the connection is lost before or after an update has reached the server. */
let down: "" | "before" | "after";
/** Set: a change is sent for approval, as this plan. `proposed`: the commands that are. */
let plan: string;
let proposed: string[];
/** What became of the plans; the server says it when it is asked about one. Empty: it can't. */
let decided: string;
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
    task: [{ id: "t1", name: "Task", quote_id: "q1" }],
    deal: [{ id: "d1", name: "Old", memo: "", story: "" }],
    visit: [{ id: "v1", name: "Visit", state: "open", memo: "", note: "", owner_id: "p1" }],
  };
  sent = [];
  held = unread = question = keeps = answers = null;
  refuse = plan = down = "";
  proposed = ["update"];
  decided = "waiting";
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
        if (name === "plan" && decided)
          return Response.json({ value: { id: body.id, status: decided }, denied: [] });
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
      const old = rows.find((r) => r.id === body.id);
      const error = refuse || (body.id && !old ? "no such record" : "");
      const next = { ...old, ...body, id: old?.id ?? `made${rows.length}` } as Row;
      const row = keeps?.(next) ?? next;
      const proposes = !!plan && proposed.includes(verb);
      if (
        !error &&
        verb !== "bulk_create" &&
        !proposes &&
        !(verb === "update" && down === "before")
      )
        tables[name] = old
          ? rows.flatMap((r) => (r !== old ? r : verb === "delete" ? [] : row))
          : [...rows, row];
      if (held) await new Promise<void>((go) => held!.push(go));
      if (error) return Response.json({ error }, { status: 400 });
      if (down && verb === "update") throw new TypeError("Failed to fetch");
      if (proposes)
        return Response.json({ plan_id: plan, status: "approval_required" }, { status: 202 });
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
        confirm={async (message) => {
          asked.push(message);
          return reply === true;
        }}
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

/** The form on top: the page's, or the one of a new record over a picker. */
const top = () => document.querySelector(".rp-stack") ?? container;
const box = (name: string) =>
  top().querySelector<HTMLInputElement>(`.record .fields [id$="-${name}"]`)!;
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
  [...top().querySelectorAll<HTMLButtonElement>(".record button")].find(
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
async function comeBack(hours = 1) {
  const now = vi.spyOn(Date, "now").mockReturnValue(Date.now() + hours * 3_600_000);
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

describe("what could not be saved in the new record stays in its form", () => {
  const tooMuch = "99999999999999999999.99";
  const outOfRange = "lead.amount is out of range";
  const text = () => container.querySelector(".record")!.textContent!;
  const commands = () => sent.map(([command]) => command);
  /** A lead of 45 is being made; then a note and `amount` are typed, and the first answer comes. */
  const typedOn = async (amount: string, refusal = "") => {
    await open(lead, "new");
    await type("name", "Roof");
    await type("amount", "45");
    held = [];
    await ctrlS();
    await type("note", "Ada");
    await type("amount", amount);
    refuse = refusal;
    await answer();
    refuse = "";
  };

  it("a refused update with two fields: both are there, and go again in one update", async () => {
    await typedOn(tooMuch, outOfRange);
    expect(commands()).toEqual(["lead.create", "lead.update"]);
    expect(location.hash).toContain("id=made1");
    expect([box("note").value, box("amount").value]).toEqual(["Ada", tooMuch]);
    expect(box("amount").getAttribute("aria-invalid")).toBe("true");
    expect(text()).toContain("out of range");
    expect(said.at(-1)).toContain("out of range");
    expect([button("Save").disabled, button("Discard").disabled]).toEqual([false, false]);
    await type("amount", "450");
    // An amount is written out once its box is left.
    await act(async () => box("note").focus());
    await click("Save");
    expect(sent.slice(2)).toEqual([update({ note: "Ada", amount: 45000 }, "made1")]);
    expect([box("note").value, box("amount").value]).toEqual(["Ada", "450.00"]);
    expect(button("Save").disabled).toBe(true);
    expect(tables.lead).toHaveLength(2);
  });

  it("text that is no amount stays as it was typed, and the valid field with it", async () => {
    await typedOn("45x");
    expect(commands()).toEqual(["lead.create"]);
    expect([box("note").value, box("amount").value]).toEqual(["Ada", "45x"]);
    expect(box("amount").getAttribute("aria-invalid")).toBe("true");
    expect(text()).toContain("Amount must be an amount like 12.50");
    await type("amount", "450");
    await ctrlS();
    expect(sent.slice(1)).toEqual([update({ note: "Ada", amount: 45000 }, "made1")]);
  });

  it("Discard shows what the record holds, and nothing is sent", async () => {
    await typedOn("45x");
    await act(async () => box("note").focus());
    await click("Discard");
    expect([box("note").value, box("amount").value]).toEqual(["", "45.00"]);
    expect([commands(), button("Save").disabled]).toEqual([["lead.create"], true]);
    await press("Escape");
    expect([asked, location.hash.includes("id=")]).toEqual([[], false]);
  });

  it.each<[string, boolean | "save", boolean, number]>([
    ["stays", false, true, 1],
    ["goes without saving", true, false, 1],
    ["saves, and goes", "save", false, 2],
  ])("leaving asks: the person %s", async (_what, says, stays, requests) => {
    await typedOn("45x");
    if (says === "save") await type("amount", "450");
    reply = says;
    await press("Escape");
    expect(asked).toEqual(["Your changes are not saved yet."]);
    expect([location.hash.includes("id=made1"), sent.length]).toEqual([stays, requests]);
    if (stays) expect(box("amount").value).toBe("45x");
  });

  it.each(["Escape", "Save and continue"])(
    "%s pressed while the record is made does not take the form away",
    async (way) => {
      await open(lead, "new");
      await type("name", "Roof");
      held = [];
      reply = way === "Escape" ? false : "save";
      if (way === "Escape") await ctrlS();
      await press("Escape");
      await type("amount", "45x");
      await answer();
      expect(asked).toHaveLength(1);
      expect([location.hash.includes("id=made1"), box("amount").value]).toEqual([true, "45x"]);
      expect(commands()).toEqual(["lead.create"]);
    },
  );

  it.each(["before", "after"] as const)("the connection is lost %s it is stored", async (when) => {
    await open(lead, "new");
    await type("name", "Roof");
    held = [];
    await ctrlS();
    await type("note", "Ada");
    down = when;
    await answer();
    down = "";
    expect(box("note").value).toBe("Ada");
    expect(said.at(-1)).toContain("server");
    // The record is read again: what it turns out to hold is not unsaved, and is not sent again.
    expect(button("Save").disabled).toBe(when === "after");
    await ctrlS();
    const again = when === "after" ? [] : [update({ note: "Ada" }, "made1")];
    expect(sent.slice(1)).toEqual([update({ note: "Ada" }, "made1"), ...again]);
    expect(tables.lead!.at(-1)!.note).toBe("Ada");
  });

  it("stays when it was sent for approval, and is not sent twice", async () => {
    await open(lead, "new");
    await type("name", "Roof");
    held = [];
    await ctrlS();
    await type("note", "Ada");
    plan = "plan1";
    await answer();
    expect(commands()).toEqual(["lead.create", "lead.update"]);
    expect(said.at(-1)).toContain("Sent for approval");
    expect([box("note").value, button("Save").disabled]).toEqual(["Ada", false]);
    await ctrlS();
    expect(commands()).toEqual(["lead.create", "lead.update"]);
  });

  it("keeps a name that was typed and not picked", async () => {
    await open(lead, "new");
    await type("name", "Roof");
    held = [];
    await ctrlS();
    await type("owner_id", "Nobody");
    await act(async () => box("note").focus());
    await answer();
    expect([box("owner_id").value, button("Save").disabled]).toEqual(["Nobody", false]);
    expect(commands()).toEqual(["lead.create"]);
    await type("owner_id", "Beta");
    await ctrlS();
    expect(sent.slice(1)).toEqual([update({ owner_id: "p2" }, "made1")]);
  });

  it("keeps what is typed after the last of the five updates", async () => {
    await open(lead, "new");
    await type("name", "Roof");
    held = [];
    await ctrlS();
    for (let n = 0; held.length; n++) {
      await type("note", `text ${n}`);
      await answer(true);
    }
    held = null;
    expect(sent).toHaveLength(6);
    expect([box("note").value, button("Save").disabled]).toEqual(["text 5", false]);
    await ctrlS();
    expect(sent.slice(6)).toEqual([update({ note: "text 5" }, "made1")]);
  });

  it("sends again only what a later update could not store", async () => {
    await open(lead, "new");
    await type("name", "Roof");
    held = [];
    await ctrlS();
    await type("amount", "450");
    await answer(true);
    await type("note", "Ada");
    refuse = "lead.note is too short";
    await answer();
    refuse = "";
    expect(box("note").value).toBe("Ada");
    await ctrlS();
    expect(sent.slice(1)).toEqual([
      update({ amount: 45000 }, "made1"),
      update({ note: "Ada" }, "made1"),
      update({ note: "Ada" }, "made1"),
    ]);
  });

  it("can be read and discarded by somebody who may make records but not change them", async () => {
    await open({ ...lead, can_update: false }, "new");
    await type("name", "Roof");
    held = [];
    await ctrlS();
    await type("note", "Ada");
    refuse = "You may not change this";
    await answer();
    expect(box("note").value).toBe("Ada");
    await click("Discard");
    expect([text().includes("Ada"), button("Save")]).toEqual([false, undefined]);
    expect(text()).toContain("Read only for you");
  });

  it("leaves the person in the box they type in", async () => {
    await open(lead, "new");
    await type("name", "Roof");
    held = [];
    await ctrlS();
    await type("amount", "45x");
    await type("note", "Ad");
    const el = box("note");
    await answer();
    expect(document.activeElement).toBe(el);
    await type("note", "Ada");
    await type("amount", "1");
    await ctrlS();
    expect(sent.slice(1)).toEqual([update({ note: "Ada", amount: 100 }, "made1")]);
  });

  it("a text that the server trims is not sent again", async () => {
    keeps = (row) => ({ ...row, name: String(row.name).trim() });
    await open(lead, "new");
    await type("name", "Roof ");
    await ctrlS();
    expect(commands()).toEqual(["lead.create"]);
  });

  it("its record, opened again later, is not drawn as a new one before it is read", async () => {
    await typedOn("45x");
    await click("Discard");
    await press("Escape");
    // The list does not hold it any more, so it is read by itself.
    const { lead: rows } = tables;
    tables.lead = rows!.slice(0, 1);
    await comeBack();
    tables.lead = rows!;
    unread = [];
    await act(async () => void (location.hash = "#/m/lead?view=list&id=made1&full=1"));
    await settle();
    expect(container.querySelector(".record")).toBeNull();
    const reads: (() => void)[] = unread;
    unread = null;
    await act(async () => reads.forEach((go) => go()));
    await settle();
    expect([box("name").value, button("Create")]).toEqual(["Roof", undefined]);
  });

  it("New after it is an empty form, which makes a record of its own", async () => {
    await typedOn("45x");
    await click("Discard");
    await act(async () => void (location.hash = "#/m/lead?view=list&id=new&full=1"));
    await settle();
    expect([box("name").value, box("amount").value]).toEqual(["", ""]);
    await type("name", "Wall");
    await ctrlS();
    expect(commands()).toEqual(["lead.create", "lead.create"]);
  });

  it("Add a line opens no line while something is not saved", async () => {
    await open(order, "new");
    await type("name", "Offer");
    held = [];
    await click("Add a line");
    await type("memo", "second");
    refuse = "quote.memo is too short";
    await answer();
    expect(commands()).toEqual(["quote.create", "quote.update"]);
    expect([box("memo").value, location.hash.includes("id=made1")]).toEqual(["second", true]);
  });

  it("a copy with lines keeps it too, and copies its lines once", async () => {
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
    refuse = "quote.memo is too short";
    await answer();
    refuse = "";
    expect(box("memo").value).toBe("second");
    await ctrlS();
    expect(commands()).toEqual([
      "quote.create",
      "quote_line.bulk_create",
      "quote.update",
      "quote.update",
    ]);
  });
});

describe("a field that the save itself locks", () => {
  it.each(["new", "v1"])(
    "shows what was typed in it, and never calls it saved (%s)",
    async (id) => {
      keeps = (row) => ({ ...row, state: "closed" });
      await open(visit, id);
      await type(id === "new" ? "name" : "memo", "called");
      held = [];
      await ctrlS();
      await type("note", "late");
      if (id === "new") refuse = "visit.note can no longer be changed";
      await answer();
      refuse = "";
      expect(box("note").value).toBe("late");
      const before = sent.length;
      said = [];
      await ctrlS();
      expect([sent.length, said]).toEqual([before, ["Your changes are not saved yet."]]);
      expect(box("note").value).toBe("late");
      // What can be changed is saved all the same.
      await type("memo", "called back");
      await ctrlS();
      expect(sent.at(-1)![1]).toEqual({ id: id === "new" ? "made1" : id, memo: "called back" });
      expect(box("note").value).toBe("late");
      await click("Ping");
      expect(sent.at(-1)![0]).toBe("visit.ping");
      reply = "save";
      await press("Escape");
      expect([asked.length, location.hash.includes("id=")]).toEqual([1, true]);
      await click("Discard");
      expect(container.querySelector(".record")!.textContent).not.toContain("late");
    },
  );
});

it("an existing record keeps what a second save could not store", async () => {
  await saving("note", "two");
  await type("note", "three");
  await type("amount", "99999999999999999999.99");
  await answer();
  refuse = "lead.amount is out of range";
  await ctrlS();
  refuse = "";
  expect([box("note").value, box("amount").value]).toEqual(["three", "99999999999999999999.99"]);
  await type("amount", "450");
  await ctrlS();
  expect(sent.at(-1)).toEqual(update({ note: "three", amount: 45000 }));
});

describe("a new record made over a picker, with something that is not saved", () => {
  const dialog = () => document.querySelector(".rp-stack");
  /** Delta is being made from the owner's picker; then a code that the server refuses is typed. */
  const delta = async () => {
    await open(lead, "r1");
    await act(async () => box("owner_id").focus());
    await type("owner_id", "Nobody");
    await act(async () => {
      const create = [...document.querySelectorAll('.rp-pop [role="option"]')].at(-1)!;
      create.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, cancelable: true }));
    });
    await settle();
    await type("name", "Delta");
    held = [];
    await ctrlS();
    await type("code", "7");
    // Escape does not take the form away before the answer is there.
    await press("Escape");
    refuse = "person.code is taken";
    await answer();
    refuse = "";
    expect(dialog()).not.toBeNull();
    expect([box("code").value, box("code").getAttribute("aria-invalid")]).toEqual(["7", "true"]);
    // Nothing is picked yet: the picker below still shows the name that was looked for.
    expect(container.querySelector<HTMLInputElement>('[id$="-owner_id"]')!.value).toBe("Nobody");
  };
  const made = (values: object) => ["person.update", { id: "made3", ...values }];

  it("stays open, and the record is picked once it is saved", async () => {
    await delta();
    await type("code", "8");
    await ctrlS();
    expect(dialog()).toBeNull();
    expect(box("owner_id").value).toBe("Delta");
    await ctrlS();
    expect(sent.map(([command]) => command)).toEqual([
      "person.create",
      "person.update",
      "person.update",
      "lead.update",
    ]);
    expect(sent.slice(2)).toEqual([made({ code: 8 }), update({ owner_id: "made3" })]);
  });

  it("shows what an earlier update stored", async () => {
    await open(lead, "r1");
    await type("owner_id", "Nobody");
    await act(async () => {
      const create = [...document.querySelectorAll('.rp-pop [role="option"]')].at(-1)!;
      create.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, cancelable: true }));
    });
    await settle();
    await type("name", "Delta");
    held = [];
    await ctrlS();
    await type("code", "7");
    await answer(true);
    await type("name", "Alpha");
    refuse = "person.name is taken";
    await answer();
    refuse = "";
    expect([box("name").value, box("code").value]).toEqual(["Alpha", "7"]);
    await type("name", "Delta 2");
    await ctrlS();
    expect(sent.slice(1)).toEqual([
      made({ code: 7 }),
      made({ name: "Alpha" }),
      made({ name: "Delta 2" }),
    ]);
  });

  it("is picked as it was made when the rest is discarded", async () => {
    await delta();
    await click("Discard");
    expect([dialog(), box("owner_id").value, asked]).toEqual([null, "Delta", []]);
  });

  it("is picked without the rest when the person closes it", async () => {
    await delta();
    await press("Escape");
    expect([asked.length, !!dialog()]).toEqual([1, true]);
    reply = true;
    await press("Escape");
    expect([dialog(), box("owner_id").value]).toEqual([null, "Delta"]);
    await ctrlS();
    expect(sent.slice(2)).toEqual([update({ owner_id: "made3" })]);
  });
});

it("the sheet of a phone goes on with what is not saved too", async () => {
  const media = { matches: true, addEventListener() {}, removeEventListener() {} };
  vi.stubGlobal("matchMedia", () => media);
  await open(lead, "new");
  expect(container.querySelector(".record.sheet.phone")).not.toBeNull();
  await type("name", "Roof");
  held = [];
  await ctrlS();
  await type("amount", "45x");
  await answer();
  expect([box("amount").value, location.hash.includes("id=made1")]).toEqual(["45x", true]);
  await type("amount", "450");
  await click("Save");
  expect(sent.slice(1)).toEqual([update({ amount: 45000 }, "made1")]);
});

describe("what was sent for approval is not sent again while it waits", () => {
  const waiting = "Lead, waiting for approval";
  /** The memo of the record is sent for approval, as plan1. */
  const pending = async (values: Record<string, string> = { memo: "Ada" }) => {
    await open(lead, "r1");
    for (const [name, text] of Object.entries(values)) await type(name, text);
    plan = "plan1";
    await ctrlS();
    plan = "plan2";
    said = [];
  };
  /** Somebody else changed the record, and the person comes back to the window. */
  const readAgain = async (values: object, of = "lead", hours = 1) => {
    tables[of] = [{ ...tables[of]![0]!, ...values }];
    await comeBack(hours);
  };

  it("an existing record: by Ctrl+S, Enter or Save, and it is said", async () => {
    await pending();
    await ctrlS();
    await click("Save");
    await act(async () =>
      container.querySelector<HTMLFormElement>(".record form")!.requestSubmit(),
    );
    await settle();
    expect(sent).toEqual([update({ memo: "Ada" })]);
    expect(said).toEqual([waiting, waiting, waiting]);
    // It does not look saved.
    expect([box("memo").value, button("Save").disabled]).toEqual(["Ada", false]);
  });

  it("nor while the server can't say what became of it", async () => {
    await pending();
    decided = "";
    await ctrlS();
    expect([sent.length, said]).toEqual([1, [waiting]]);
  });

  it("nor twice at once when it is asked for again", async () => {
    await pending();
    decided = "rejected";
    unread = [];
    await ctrlS();
    await ctrlS();
    const reads: (() => void)[] = unread;
    unread = null;
    await act(async () => reads.forEach((go) => go()));
    await settle();
    expect(sent).toEqual([update({ memo: "Ada" }), update({ memo: "Ada" })]);
  });

  it("a changed value goes with the one that waits, so that one request holds the form", async () => {
    await pending({ memo: "Ada", note: "two" });
    await type("note", "three");
    await ctrlS();
    await ctrlS();
    expect(sent).toEqual([
      update({ note: "two", memo: "Ada" }),
      update({ note: "three", memo: "Ada" }),
    ]);
    // The first is granted: what is left waits in the second.
    await readAgain({ note: "two", memo: "Ada" });
    await ctrlS();
    expect([sent.length, box("note").value]).toEqual([2, "three"]);
    await press("Escape");
    expect([asked, onPage()]).toEqual([[], false]);
  });

  it("a value put back to what waits is not new; one put back after another was sent is", async () => {
    await pending();
    await type("memo", "Bob");
    await type("memo", "Ada");
    await ctrlS();
    expect(sent).toHaveLength(1);
    await type("memo", "Bob");
    await ctrlS();
    await type("memo", "Ada");
    await ctrlS();
    expect(sent.map(([, body]) => body.memo)).toEqual(["Ada", "Bob", "Ada"]);
  });

  it("one of two values put back to what is stored: the other is asked for alone", async () => {
    await pending({ memo: "Ada", note: "two" });
    await type("note", "one");
    await ctrlS();
    expect(sent.slice(1)).toEqual([update({ memo: "Ada" })]);
    await type("memo", "");
    expect(button("Save").disabled).toBe(true);
  });

  it("the same amount written in another way is not new", async () => {
    await pending({ amount: "45" });
    await type("amount", "45.00");
    await ctrlS();
    expect(sent).toEqual([update({ amount: 4500 })]);
  });

  it("Discard shows what is stored; the same typed again still waits", async () => {
    await pending();
    await click("Discard");
    expect([box("memo").value, button("Save").disabled]).toEqual(["", true]);
    await type("memo", "Ada");
    await ctrlS();
    expect([sent.length, said]).toEqual([1, [waiting]]);
  });

  it.each(["rejected", "failed", "expired"])("is sent again once it was %s", async (state) => {
    await pending();
    decided = state;
    await ctrlS();
    expect(sent).toEqual([update({ memo: "Ada" }), update({ memo: "Ada" })]);
    expect(said).toEqual(["Sent for approval."]);
    decided = "waiting";
    await ctrlS();
    expect(sent).toHaveLength(2);
  });

  it("nothing is unsaved once it was granted and the record is read again", async () => {
    await pending({ memo: "Ada", amount: "45" });
    await readAgain({ memo: "Ada", amount: 4500 });
    expect([box("memo").value, button("Save").disabled]).toEqual(["Ada", true]);
    // As after any save, the form shows what somebody stores later.
    await readAgain({ memo: "Eve" }, "lead", 2);
    expect([box("memo").value, button("Save").disabled]).toEqual(["Eve", true]);
  });

  it("what was typed over it stays when it is granted", async () => {
    await pending({ amount: "45" });
    await type("amount", "450");
    await readAgain({ amount: 4500 });
    expect(box("amount").value).toBe("450");
    await ctrlS();
    expect(sent.slice(1)).toEqual([update({ amount: 45000 })]);
  });

  it("Save finds out that it was granted meanwhile", async () => {
    await pending({ amount: "45" });
    tables.lead = [{ ...tables.lead![0]!, amount: 4500 }];
    decided = "approved";
    await ctrlS();
    expect([sent.length, said, button("Save").disabled]).toEqual([1, ["Saved"], true]);
  });

  it("shows what somebody stored after it was granted, and it can be asked for again", async () => {
    await pending();
    tables.lead = [{ ...tables.lead![0]!, memo: "Eve" }];
    decided = "approved";
    await ctrlS();
    expect([box("memo").value, button("Save").disabled, sent.length]).toEqual(["Eve", true, 1]);
    await type("memo", "Ada");
    await ctrlS();
    expect(sent.slice(1)).toEqual([update({ memo: "Ada" })]);
  });

  it("leaving does not ask about it, but about anything else that is typed", async () => {
    await pending();
    await type("note", "two");
    await press("Escape");
    expect([asked.length, onPage()]).toEqual([1, true]);
    await type("note", "one");
    await type("amount", "45x");
    await press("Escape");
    expect([asked.length, onPage()]).toEqual([2, true]);
    await type("amount", "100.00");
    await type("owner_id", "Nobody");
    await act(async () => box("note").focus());
    await press("Escape");
    expect([asked.length, onPage()]).toEqual([3, true]);
    await type("owner_id", "Alpha");
    await press("Escape");
    expect([asked.length, onPage(), sent.length]).toEqual([3, false, 1]);
  });

  it("leaving asks about text in a field that was locked since", async () => {
    await open(visit, "v1");
    await type("memo", "Ada");
    plan = "plan1";
    await ctrlS();
    await type("note", "late");
    await readAgain({ state: "closed" }, "visit");
    await press("Escape");
    expect([asked.length, box("note").value]).toEqual([1, "late"]);
  });

  it("closing the tab does not ask about it either", async () => {
    await pending();
    const close = () => {
      const e = new Event("beforeunload", { cancelable: true });
      dispatchEvent(e);
      return e.defaultPrevented;
    };
    expect(close()).toBe(false);
    await type("note", "two");
    expect(close()).toBe(true);
  });

  it("Save and continue goes on once all of it waits", async () => {
    await open(lead, "r1");
    await type("memo", "Ada");
    plan = "plan1";
    reply = "save";
    await press("Escape");
    expect([asked.length, onPage(), sent.length]).toEqual([1, false, 1]);
  });

  it("an action waits for it, and sends nothing twice", async () => {
    await pending();
    await click("Ping");
    await click("Ping");
    expect([sent.length, said]).toEqual([1, [waiting, waiting]]);
    await click("Discard");
    await click("Ping");
    expect(sent.at(-1)![0]).toBe("lead.ping");
  });

  it("the question of an app is not asked again for the same change", async () => {
    await pending();
    question = "Sure?";
    await ctrlS();
    expect([asked, sent.length]).toEqual([[], 1]);
  });

  it("a copy is still made only of what is saved", async () => {
    await pending();
    await act(async () =>
      container.querySelector<HTMLElement>('.record [aria-label="More actions"]')!.click(),
    );
    await act(async () =>
      [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')]
        .find((x) => x.textContent!.includes("Duplicate"))!
        .click(),
    );
    await settle();
    expect(said).toEqual(["You have unsaved changes. Save or discard them first."]);
    expect(onPage()).toBe(true);
  });

  it.each(["waiting", "approved"])(
    "a new record: no second one is asked for (%s)",
    async (state) => {
      await open(lead, "new");
      await type("name", "Roof");
      plan = "plan1";
      proposed = ["create"];
      await ctrlS();
      decided = state;
      await ctrlS();
      await click("Create");
      expect(sent.map(([command]) => command)).toEqual(["lead.create"]);
      expect(said.at(-1)).toBe(state === "waiting" ? waiting : "Approved");
      await press("Escape");
      expect([asked, location.hash.includes("id=")]).toEqual([[], false]);
    },
  );

  it("a new record that was declined, or changed, is asked for again", async () => {
    await open(lead, "new");
    await type("name", "Roof");
    plan = "plan1";
    proposed = ["create"];
    await ctrlS();
    await type("name", "Wall");
    await ctrlS();
    decided = "rejected";
    await ctrlS();
    expect(sent.map(([, body]) => body.name)).toEqual(["Roof", "Wall", "Wall"]);
  });

  it("Add a line on a new record asks for the record once", async () => {
    await open(order, "new");
    await type("name", "Offer");
    plan = "plan1";
    proposed = ["create"];
    await click("Add a line");
    await click("Add a line");
    expect(sent.map(([command]) => command)).toEqual(["quote.create"]);
  });

  it("a picker's dialog: the late change is asked for once, and closing it picks the record", async () => {
    await open(lead, "r1");
    await type("owner_id", "Nobody");
    await act(async () => {
      const create = [...document.querySelectorAll('.rp-pop [role="option"]')].at(-1)!;
      create.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, cancelable: true }));
    });
    await settle();
    await type("name", "Delta");
    held = [];
    await ctrlS();
    await type("code", "7");
    plan = "plan1";
    await answer();
    await ctrlS();
    expect(sent.map(([command]) => command)).toEqual(["person.create", "person.update"]);
    expect(box("code").value).toBe("7");
    await press("Escape");
    expect([asked, document.querySelector(".rp-stack")]).toEqual([[], null]);
    expect(box("owner_id").value).toBe("Delta");
  });
});

/** Back, the browser's own: it answers a while later, by the real clock. */
const back = async () => {
  await act(async () => {
    const there = new Promise((done) => addEventListener("popstate", done, { once: true }));
    history.back();
    await there;
  });
  await settle();
};
/** Each way out of a record. */
const exits: [string, () => Promise<void>][] = [
  ["Escape", () => press("Escape")],
  [
    "a link",
    async () => {
      await act(async () => void (location.hash = "#/m/person?view=list"));
      await settle();
    },
  ],
  ["Back", back],
  [
    "the pager",
    async () => {
      const next = container.querySelector<HTMLElement>('[aria-label^="Next record"]')!;
      await act(async () => next.click());
      await settle();
    },
  ],
];

describe.each(exits)("Discard changes discards, on the way out by %s", (_way, leave) => {
  /** How many requests were sent when the question was asked. */
  let before: number;
  const start = async () => {
    tables.lead!.push({ ...tables.lead![0]!, id: "r2", name: "Next" });
    history.replaceState(null, "", "#/m/lead?view=list");
    history.pushState(null, "", "#/m/lead?view=list&id=r1");
    await open(lead, "r1");
    before = -1;
    reply = true;
    const ask = nav.ask!;
    nav.ask = (...question) => {
      before = updates().length;
      return ask(...question);
    };
    await type("memo", "called");
    held = [];
  };
  const gone = () => expect(onPage()).toBe(false);
  const updates = () =>
    sent.filter(([c]) => c === "lead.update").map(([, x]) => ({ ...x, id: undefined }));

  it.each<[string, () => Promise<unknown>]>([
    ["an action", () => click("Ping")],
    [
      "Save and continue",
      async () => {
        void nav.save!();
        await settle();
      },
    ],
  ])("after %s: it is asked only once nothing is on its way", async (_what, begin) => {
    await start();
    await begin();
    await type("note", "two");
    await leave();
    await answer(true);
    // The second save is on its way: that text can't be called back, so nobody is asked about it.
    expect([updates(), asked, onPage()]).toEqual([[{ memo: "called" }, { note: "two" }], [], true]);
    await type("note", "three");
    await answer();
    expect([updates().length, asked.length, before]).toEqual([2, 1, 2]);
    gone();
  });

  it("after an action: nothing is asked when all of it is saved", async () => {
    await start();
    await click("Ping");
    await type("note", "two");
    await leave();
    await answer(true);
    await answer();
    expect([updates(), asked]).toEqual([[{ memo: "called" }, { note: "two" }], []]);
    expect(sent.at(-1)).toEqual(["lead.ping", { id: "r1" }]);
    gone();
  });

  it("after an action: what the second save could not store is discarded", async () => {
    await start();
    await click("Ping");
    await type("note", "two");
    await leave();
    refuse = "lead.note is too long";
    await answer(true);
    await answer();
    refuse = "";
    // The action does not run, and nothing is sent after the question.
    expect([sent.length, updates().length, asked.length, before]).toEqual([2, 2, 1, 2]);
    gone();
  });

  it("after an action: nor is it sent when Discard is pressed in the form", async () => {
    await start();
    await click("Ping");
    await type("note", "two");
    await click("Discard");
    await leave();
    await answer();
    expect([updates(), asked]).toEqual([[{ memo: "called" }], []]);
    gone();
  });

  it("with Ctrl+S pressed again on the way out", async () => {
    await start();
    await ctrlS();
    await type("note", "two");
    await leave();
    await act(async () => box("note").focus());
    await ctrlS();
    await answer(true);
    expect([updates().length, asked]).toEqual([2, []]);
    await answer();
    expect([updates().length, asked]).toEqual([2, []]);
    gone();
  });
});

it.each([
  ["before", ["quote_line.update", "quote.update"]],
  ["after", ["quote.update", "quote_line.update"]],
])("Discard changes discards, also with a line that was sent %s the record", async (when, both) => {
  await open(order, "q1");
  held = [];
  // The memo is saved, and Ctrl+S is pressed once more; what is typed then waits for the line.
  const memo = async () => {
    await type("memo", "one");
    await ctrlS();
    await ctrlS();
  };
  if (when === "after") await memo();
  const quantity = container.querySelector<HTMLInputElement>('[id="ln-quote_line-l1-quantity"]')!;
  await act(async () => quantity.focus());
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(quantity, "4");
    quantity.dispatchEvent(new Event("input", { bubbles: true }));
  });
  void nav.save!();
  await settle();
  if (when === "before") await memo();
  expect(sent.map(([command]) => command)).toEqual(both);
  await act(async () => held!.splice(both.indexOf("quote.update"), 1)[0]!());
  await settle();
  await type("memo", "two");
  reply = true;
  await press("Escape");
  expect(asked).toEqual([]);
  await answer();
  expect(sent.flatMap(([, body]) => body.memo ?? [])).toEqual(["one", "two"]);
  expect([asked, location.hash.includes("id=")]).toEqual([[], false]);
});

it("Save and continue on a new record goes on to where the person wanted to go", async () => {
  await open(lead, "new");
  await type("name", "Roof");
  reply = "save";
  await press("Escape");
  expect(sent.map(([command]) => command)).toEqual(["lead.create"]);
  expect([asked.length, location.hash.includes("id=")]).toEqual([1, false]);
});

describe("Add a line on a new record, with something typed during its save", () => {
  const lines = () => document.querySelectorAll('.lines-sheet, [id^="ln-quote_line-new-"]').length;
  const go = async (to: string) => {
    await act(async () => void (location.hash = `#/m/quote?view=list${to}`));
    await settle();
  };
  const add = async () => {
    await open(order, "new");
    await type("name", "Offer");
    held = [];
    await click("Add a line");
    await type("memo", "second");
  };
  const commands = ["quote.create", "quote.update"];

  it("opens the line once, when all of it is saved", async () => {
    await add();
    await answer(true);
    expect(lines()).toBe(0);
    await answer();
    expect(sent.map(([command]) => command)).toEqual(commands);
    expect(location.hash).toContain("id=made1");
    expect(lines()).toBeGreaterThan(0);
    reply = true;
    await go("");
    await go("&id=made1&full=1");
    expect([box("memo").value, lines()]).toEqual(["second", 0]);
  });

  it.each([
    ["at once", false],
    ["only later", true],
  ])("opens none later when the person leaves, the record read %s", async (_when, slow) => {
    await add();
    await press("Escape");
    if (slow) unread = [];
    await answer(true);
    await answer();
    const reads = unread ?? [];
    unread = null;
    await act(async () => reads.forEach((done) => done()));
    await settle();
    expect(sent.map(([command]) => command)).toEqual(commands);
    expect([asked, location.hash.includes("id=")]).toEqual([[], false]);
    await go("&id=made1&full=1");
    expect([box("memo").value, lines()]).toEqual(["second", 0]);
  });

  it("opens none later when a part of it could not be saved", async () => {
    await add();
    refuse = "quote.memo is too short";
    await answer();
    refuse = "";
    await ctrlS();
    await go("");
    await go("&id=made1&full=1");
    expect([box("memo").value, lines()]).toEqual(["second", 0]);
  });
});

/** Opens the form of a new record from the picker that is on the screen. */
async function createFrom(input: HTMLInputElement) {
  await act(async () => input.focus());
  await act(async () => input.click());
  await act(async () => {
    const create = [...document.querySelectorAll('.rp-pop [role="option"]')].at(-1)!;
    create.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, cancelable: true }));
  });
  await settle();
  expect(document.querySelector(".rp-stack")).not.toBeNull();
}
const dialogOpen = () => !!document.querySelector(".rp-stack");
/** Deletes the record of the form on top, by its More menu. */
async function deleteIt() {
  await act(async () =>
    top().querySelector<HTMLElement>('.record [aria-label="More actions"]')!.click(),
  );
  await act(async () =>
    [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')]
      .find((x) => x.textContent!.includes("Delete"))!
      .click(),
  );
  await act(async () =>
    [...document.querySelectorAll<HTMLElement>('[role="alertdialog"] button')]
      .find((x) => x.textContent === "Delete")!
      .click(),
  );
  await settle();
}

describe("a record that was made in a picker's dialog and deleted again is not picked", () => {
  const input = (name: string) =>
    container.querySelector<HTMLInputElement>(`.record [id$="-${name}"]`)!;
  /** Delta is made in the dialog; the code typed meanwhile is refused, so the form stays. */
  const half = async () => {
    await open(lead, "r1");
    await createFrom(input("owner_id"));
    await type("name", "Delta");
    held = [];
    await ctrlS();
    await type("code", "7");
    refuse = "person.code is taken";
    await answer();
    refuse = "";
    expect(tables.person!.at(-1)).toMatchObject({ id: "made3", name: "Delta" });
  };

  it("by its own More menu", async () => {
    await half();
    await deleteIt();
    expect([dialogOpen(), asked, input("owner_id").value]).toEqual([false, [], "Alpha"]);
    expect(sent.at(-1)).toEqual(["person.delete", { id: "made3" }]);
    expect(said.at(-1)).toBe("Person deleted");
  });

  it.each(["Escape", "Discard"])("by somebody else, then %s", async (end) => {
    await half();
    tables.person = tables.person!.filter((r) => r.id !== "made3");
    reply = true;
    if (end === "Discard") await click("Discard");
    else await press("Escape");
    expect([dialogOpen(), input("owner_id").value]).toEqual([false, "Alpha"]);
    expect(said.at(-1)).toBe("This record no longer exists, or you may not see it");
  });

  it("but is when the server does not say that it is gone", async () => {
    await half();
    const server = fetch;
    vi.stubGlobal("fetch", (url: string, init?: RequestInit) =>
      String(url).includes("person/get")
        ? Promise.resolve(Response.json({ error: "forbidden" }, { status: 403 }))
        : server(url, init),
    );
    await click("Discard");
    expect([dialogOpen(), input("owner_id").value]).toEqual([false, "Delta"]);
  });

  it("but is while its delete waits for approval", async () => {
    await half();
    plan = "plan1";
    proposed = ["delete"];
    reply = true;
    await deleteIt();
    expect([dialogOpen(), input("owner_id").value]).toEqual([false, "Delta"]);
  });

  it("after a line was added to it: the field holds again what it held before", async () => {
    await open(task, "t1");
    await createFrom(input("quote_id"));
    await type("name", "Offer");
    await click("Add a line");
    expect([dialogOpen(), input("quote_id").value]).toEqual([true, "Offer"]);
    reply = true;
    await deleteIt();
    if (dialogOpen()) await press("Escape");
    expect([dialogOpen(), input("quote_id").value]).toEqual([false, "Quote"]);
  });
});

describe("a picker's dialog while the form behind it is being saved", () => {
  const ways: [string, () => Promise<void>][] = [
    ["Escape", () => press("Escape")],
    [
      "Close",
      async () => {
        await act(async () =>
          document.querySelector<HTMLElement>('.rp-stack [aria-label^="Close"]')!.click(),
        );
        await settle();
      },
    ],
    [
      "the backdrop",
      async () => {
        const around = document.querySelector(".rp-stack")!.closest(".overlay")!;
        await act(async () => around.dispatchEvent(new MouseEvent("mousedown", { bubbles: true })));
        await settle();
      },
    ],
  ];
  const behind = async (id: string) => {
    await open(lead, id);
    await type(id === "new" ? "name" : "memo", "Roof");
    held = [];
    await ctrlS();
    await createFrom(box("owner_id"));
  };

  it.each(ways.flatMap(([way, close]) => ["r1", "new"].map((id) => [way, id, close] as const)))(
    "closes by %s (%s)",
    async (_way, id, close) => {
      await behind(id);
      await type("name", "Delta");
      await close();
      expect([dialogOpen(), asked]).toEqual([false, []]);
      await answer();
      expect(sent).toHaveLength(1);
    },
  );

  it.each(ways)("waits for its own save, and %s does not close it", async (_way, close) => {
    await behind("r1");
    await type("name", "Delta");
    await ctrlS();
    await close();
    expect(dialogOpen()).toBe(true);
    await answer();
    expect([dialogOpen(), box("owner_id").value]).toEqual([false, "Delta"]);
  });
});

describe("a new record that is made while a dialog is open over its form", () => {
  const commands = () => sent.map(([command]) => command);
  /** The box of a form that lies under a dialog: 0 is the page's, 1 the first dialog's. */
  const under = (name: string, level = 0) =>
    [container, ...document.querySelectorAll(".rp-stack")][level]!.querySelector<HTMLInputElement>(
      `.record .fields [id$="-${name}"]`,
    )!;
  const pressIn = async (text: string) => {
    const el = [...document.querySelectorAll<HTMLElement>('.rp-pop [role="option"]')].find((o) =>
      o.textContent!.includes(text),
    )!;
    await act(async () =>
      el.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, cancelable: true })),
    );
    await settle();
  };
  /** A deal is on its way, and the contact it is for is typed in the dialog over it. */
  const typedOver = async (name = "Ada") => {
    await open(deal, "new");
    await type("name", "Roof");
    held = [];
    await ctrlS();
    await createFrom(box("contact_id"));
    if (name) await type("name", name);
  };
  const made = (values: object) => ["deal.update", { id: "made1", ...values }];

  it("asks nothing, and the form under the dialog is that of the record", async () => {
    await typedOver();
    await answer();
    expect([asked, dialogOpen(), box("name").value]).toEqual([[], true, "Ada"]);
    expect(location.hash).toContain("id=made1");
    await ctrlS();
    expect([dialogOpen(), box("contact_id").value, box("name").value]).toEqual([
      false,
      "Ada",
      "Roof",
    ]);
    expect(nav.dirty!()).toBe(true);
    await ctrlS();
    expect(commands()).toEqual(["deal.create", "contact.create", "deal.update"]);
    expect(sent.at(-1)).toEqual(made({ contact_id: "made0" }));
    expect(nav.dirty!()).toBe(false);
  });

  it("can be saved after the dialog is cancelled", async () => {
    await typedOver();
    await answer();
    await press("Escape");
    expect([dialogOpen(), asked]).toEqual([false, []]);
    await ctrlS();
    await type("memo", "call");
    await click("Save");
    expect(sent.slice(1)).toEqual([made({ memo: "call" })]);
    await press("Escape");
    expect([asked, location.hash.includes("id=")]).toEqual([[], false]);
  });

  it("keeps a dialog in which nothing is typed yet", async () => {
    await typedOver("");
    await answer();
    expect([dialogOpen(), location.hash.includes("id=made1")]).toEqual([true, true]);
  });

  it.each(["the deal", "the contact"])("both are on their way, and %s is first", async (first) => {
    await typedOver();
    await ctrlS();
    const [dealDone, contactDone] = held!;
    held = null;
    for (const done of first === "the deal" ? [dealDone, contactDone] : [contactDone, dealDone]) {
      await act(async () => done!());
      await settle();
    }
    expect([dialogOpen(), asked, box("contact_id").value]).toEqual([false, [], "Ada"]);
    expect(location.hash).toContain("id=made1");
    await ctrlS();
    // Picked before the answer, the contact is saved with what was typed meanwhile.
    expect(commands()).toEqual(["deal.create", "contact.create", "deal.update"]);
    expect(tables.deal!.slice(1)).toMatchObject([
      { id: "made1", name: "Roof", contact_id: "made0" },
    ]);
  });

  it("what is typed under a dialog that holds nothing is asked about", async () => {
    await open(deal, "d1");
    await type("memo", "call");
    await createFrom(box("contact_id"));
    await act(async () => void (location.hash = "#/m/deal?view=list"));
    await settle();
    expect([asked.length, dialogOpen()]).toEqual([1, true]);
  });

  it("the sheet of a phone goes on too", async () => {
    const media = { matches: true, addEventListener() {}, removeEventListener() {} };
    vi.stubGlobal("matchMedia", () => media);
    await typedOver();
    expect(container.querySelector(".record.sheet.phone")).not.toBeNull();
    await answer();
    expect([asked, box("name").value]).toEqual([[], "Ada"]);
    await ctrlS();
    await ctrlS();
    expect(sent.at(-1)).toEqual(made({ contact_id: "made0" }));
  });

  it("a key pressed outside both forms is the dialog's, also after the address has changed", async () => {
    await typedOver("Eva");
    // The deal's own form is the last one drawn again: nothing is read yet.
    unread = [];
    await answer();
    expect(location.hash).toContain("id=made1");
    await act(async () => (document.activeElement as HTMLElement).blur());
    await ctrlS();
    const reads = unread;
    unread = null;
    await act(async () => reads.forEach((done) => done()));
    await settle();
    expect(commands()).toEqual(["deal.create", "contact.create"]);
    expect([dialogOpen(), box("contact_id").value]).toEqual([false, "Eva"]);
  });

  it.each([
    ["saved", "", ["deal.create", "deal.update"]],
    ["refused", "deal.memo is too short", ["deal.create", "deal.update"]],
  ])("what was typed in the form before the dialog is %s", async (_what, refusal, requests) => {
    await open(deal, "new");
    await type("name", "Roof");
    held = [];
    await ctrlS();
    await type("memo", "call");
    await createFrom(box("contact_id"));
    await type("name", "Ada");
    refuse = refusal;
    await answer();
    refuse = "";
    expect([asked, commands()]).toEqual([[], requests]);
    expect([box("name").value, under("memo").value]).toEqual(["Ada", "call"]);
    // The person types on in the dialog, also when a field under it was refused.
    expect(document.activeElement).toBe(box("name"));
    await ctrlS();
    await ctrlS();
    const rest = refusal ? { memo: "call" } : {};
    expect(sent.slice(3)).toEqual([made({ ...rest, contact_id: "made0" })]);
  });

  it("a contact made in one click is picked", async () => {
    await open(deal, "new");
    await type("name", "Roof");
    held = [];
    await ctrlS();
    await type("contact_id", "Nobody");
    await pressIn("Create “Nobody”");
    const [dealDone, contactDone] = held!;
    held = null;
    await act(async () => dealDone!());
    await settle();
    await act(async () => contactDone!());
    await settle();
    expect([asked, box("contact_id").value]).toEqual([[], "Nobody"]);
    await ctrlS();
    expect(commands()).toEqual(["deal.create", "contact.create", "deal.update"]);
  });

  it("a name typed in a picker and not picked yet stays in its box", async () => {
    await open(deal, "new");
    await type("name", "Roof");
    held = [];
    await ctrlS();
    await type("contact_id", "Nobody");
    await answer();
    expect(box("contact_id").value).toBe("Nobody");
    expect(document.activeElement).toBe(box("contact_id"));
  });

  it("the large window of a long text stays open", async () => {
    await open(deal, "new");
    await type("name", "Roof");
    held = [];
    await ctrlS();
    await act(async () =>
      container.querySelector<HTMLElement>('[title="Edit full screen"]')!.click(),
    );
    await settle();
    expect(document.querySelector(".mdfull")).not.toBeNull();
    await answer();
    expect(document.querySelector(".mdfull")).not.toBeNull();
    expect([asked, location.hash.includes("id=made1")]).toEqual([[], true]);
  });

  it("a copy makes its lines once, and keeps the dialog", async () => {
    tables.deal_line = [{ id: "l1", name: "Nail", deal_id: "d1", quantity: 3 }];
    await open(deal, "d1");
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
    await createFrom(box("contact_id"));
    await type("name", "Ada");
    await answer();
    expect([asked, box("name").value]).toEqual([[], "Ada"]);
    await ctrlS();
    await ctrlS();
    expect(commands()).toEqual([
      "deal.create",
      "deal_line.bulk_create",
      "contact.create",
      "deal.update",
    ]);
  });

  it("Add a line opens none under the dialog, and none later", async () => {
    await open(deal, "new");
    await type("name", "Roof");
    held = [];
    await click("Add a line");
    await createFrom(box("contact_id"));
    await type("name", "Ada");
    await answer();
    const lines = () => document.querySelectorAll('.lines-sheet, [id^="ln-deal_line-new-"]').length;
    expect([asked, box("name").value, lines()]).toEqual([[], "Ada", 0]);
    await press("Escape");
    expect([dialogOpen(), lines()]).toEqual([false, 0]);
    await click("Add a line");
    expect([commands(), lines() > 0]).toEqual([["deal.create"], true]);
  });

  it("Save and continue stays when the dialog holds something by then", async () => {
    await open(deal, "new");
    await type("name", "Roof");
    held = [];
    reply = "save";
    await press("Escape");
    await createFrom(box("contact_id"));
    await type("name", "Ada");
    await answer();
    expect([asked.length, dialogOpen(), box("name").value]).toEqual([1, true, "Ada"]);
    expect(location.hash).toContain("id=made1");
    expect(said.at(-1)).toBe("You have unsaved changes. Save or discard them first.");
  });

  it.each([
    ["refused", () => void (refuse = "deal.name is taken")],
    ["sent for approval", () => void ((plan = "plan1"), (proposed = ["create"]))],
  ])("is %s: the dialog stays, and the form is still a new one", async (_what, server) => {
    await open(deal, "new");
    await type("name", "Roof");
    server();
    held = [];
    await ctrlS();
    await createFrom(box("contact_id"));
    await type("name", "Ada");
    await answer();
    refuse = plan = "";
    expect([asked, box("name").value, location.hash.includes("id=new")]).toEqual([[], "Ada", true]);
    expect(document.activeElement).toBe(box("name"));
    await ctrlS();
    expect(box("contact_id").value).toBe("Ada");
    await ctrlS();
    expect(commands()).toEqual(["deal.create", "contact.create", "deal.create"]);
    expect(sent.at(-1)![1]).toMatchObject({ name: "Roof", contact_id: "made0" });
  });

  it.each([false, true])("Back meanwhile asks once about the dialog (leave: %s)", async (leave) => {
    await typedOver();
    reply = leave;
    await act(async () => void (location.hash = "#/m/deal?view=list"));
    await settle();
    expect(asked).toEqual([]);
    await answer();
    expect(asked).toEqual(["You have unsaved changes. Leave and discard them?"]);
    expect([dialogOpen(), location.hash.includes("id=made1")]).toEqual([!leave, !leave]);
    expect(commands()).toEqual(["deal.create"]);
    // A page that is gone with its dialog has nothing unsaved.
    if (leave) expect(nav.dirty?.() ?? false).toBe(false);
  });

  describe("in a dialog", () => {
    /** The contact is on its way, and its company is typed in the dialog over that dialog. */
    const typedTwice = async () => {
      await open(deal, "new");
      await createFrom(box("contact_id"));
      await type("name", "Ada");
      held = [];
      await ctrlS();
      const first = document.querySelector(".rp-stack")!;
      await createFromIn(first);
    };
    const last = () => [...document.querySelectorAll(".rp-stack")].at(-1)!;
    const createFromIn = async (el: Element) => {
      const input = el.querySelector<HTMLInputElement>('.record .fields [id$="-company_id"]')!;
      await act(async () => input.focus());
      await act(async () => input.click());
      await pressIn("new company");
      expect(document.querySelectorAll(".rp-stack")).toHaveLength(2);
      const name = last().querySelector<HTMLInputElement>('.record .fields [id$="-name"]')!;
      await act(async () => name.focus());
      await act(async () => {
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(
          name,
          "Acme",
        );
        name.dispatchEvent(new Event("input", { bubbles: true }));
      });
    };

    it("the company goes to the contact, and the contact to the deal", async () => {
      await typedTwice();
      await answer();
      expect(document.querySelectorAll(".rp-stack")).toHaveLength(2);
      expect(under("name", 2).value).toBe("Acme");
      await ctrlS();
      expect(document.querySelectorAll(".rp-stack")).toHaveLength(1);
      expect([box("name").value, box("company_id").value]).toEqual(["Ada", "Acme"]);
      await ctrlS();
      expect([dialogOpen(), box("contact_id").value, asked]).toEqual([false, "Ada", []]);
      expect(commands()).toEqual(["contact.create", "company.create", "contact.update"]);
      expect(sent.at(-1)).toEqual(["contact.update", { id: "made0", company_id: "made0" }]);
    });

    it("the contact is picked when the company is cancelled", async () => {
      await typedTwice();
      await answer();
      await press("Escape");
      expect(document.querySelectorAll(".rp-stack")).toHaveLength(1);
      await press("Escape");
      expect([dialogOpen(), box("contact_id").value, asked]).toEqual([false, "Ada", []]);
      expect(commands()).toEqual(["contact.create"]);
    });

    it("a company made in one click is picked", async () => {
      await open(deal, "new");
      await createFrom(box("contact_id"));
      await type("name", "Ada");
      held = [];
      await ctrlS();
      await type("company_id", "Nobody");
      await pressIn("Create “Nobody”");
      const [contactDone, companyDone] = held!;
      held = null;
      await act(async () => contactDone!());
      await settle();
      await act(async () => companyDone!());
      await settle();
      expect([dialogOpen(), box("company_id").value]).toEqual([true, "Nobody"]);
      await ctrlS();
      expect([dialogOpen(), box("contact_id").value]).toEqual([false, "Ada"]);
      expect(commands()).toEqual(["contact.create", "company.create", "contact.update"]);
    });
  });
});

describe("the form of a new record goes on as that of the record it made", () => {
  it("in the same place of the history, with nothing unsaved", async () => {
    await open(lead, "new");
    await type("name", "Roof");
    await type("amount", "45");
    held = [];
    await ctrlS();
    await type("amount", "45.0");
    const places = history.length;
    await answer();
    expect([history.length, location.hash.includes("id=made1")]).toEqual([places, true]);
    // The same amount in other words is no change.
    expect([nav.dirty!(), button("Save").disabled]).toEqual([false, true]);
  });

  it("without the line that was asked for, when something is not saved", async () => {
    await open(order, "new");
    await type("name", "Offer");
    held = [];
    await click("Add a line");
    await type("memo", "second");
    refuse = "quote.memo is too short";
    await answer();
    expect(box("memo").value).toBe("second");
    expect(document.querySelector('.lines-sheet, [id^="ln-quote_line-new-"]')).toBeNull();
  });

  it.each(["Create", "Ctrl+S"])("with the focus where it is of use, after %s", async (way) => {
    await open(lead, "new");
    await type("name", "Roof");
    if (way === "Create") await act(async () => button("Create").focus());
    if (way === "Create") await click("Create");
    else await ctrlS();
    // The button that was pressed is off now, and a key pressed on it would go nowhere.
    const panel = container.querySelector(".record");
    expect(document.activeElement).toBe(way === "Create" ? panel : box("name"));
  });
});

describe("a new form that is replaced while its create is on its way", () => {
  const go = async (to: string) => {
    await act(async () => void (location.hash = `#/m/${to}`));
    await settle();
  };
  const press = async (el: HTMLElement) => {
    await act(async () => el.click());
    await settle();
  };
  const named = (text: string, among = ".main button") =>
    [...document.querySelectorAll<HTMLElement>(among)].find((x) => x.textContent!.includes(text))!;
  /** Another day of the calendar: its form takes the place of the one before. */
  const day = (n: number) => press(container.querySelectorAll<HTMLElement>("button.daynum")[n]!);
  const begin = async (to: string) => {
    history.replaceState(null, "", "#/m/lead?view=list");
    history.pushState(null, "", `#/m/${to}`);
    function Page() {
      const [route, to] = useRoute();
      const m = models.find((x) => x.name === route.model)!;
      return <ModelPage key={m.name} app={app} model={m} route={route} go={to} />;
    }
    await draw(<Page />);
  };
  const first = async (late?: () => Promise<void>) => {
    await begin("lead?view=calendar");
    await press(named("Month"));
    await day(10);
    await type("name", "First");
    held = [];
    await ctrlS();
    await late?.();
    await day(11);
  };
  const second = () => type("name", "Second");
  const at = (id: string) => location.hash.includes(`id=${id}`);
  const question = "Your changes are not saved yet.";

  it.each<[string, () => Promise<void>, string]>([
    ["the form of another day", async () => {}, "new"],
    ["a record that is there", () => go("lead?view=calendar&id=r1"), "r1"],
    ["a new record of another model", () => go("contact?view=list&id=new"), "new"],
  ])("asks before it leaves what is typed in %s", async (_what, then, id) => {
    await first();
    await then();
    await second();
    const place = location.hash;
    await answer();
    expect([asked, location.hash, box("name").value]).toEqual([[question], place, "Second"]);
    expect([at(id), document.activeElement, said]).toEqual([true, box("name"), ["Lead created"]]);
    await ctrlS();
    expect(sent.map(([, body]) => body.name)).toEqual(["First", "Second"]);
  });

  it("goes to the record when the person discards what is typed", async () => {
    await first();
    await second();
    reply = true;
    await answer();
    expect([asked, at("made1"), box("name").value]).toEqual([[question], true, "First"]);
  });

  it("goes to the record when nothing is typed, in the same place of the history", async () => {
    await first();
    const places = history.length;
    await answer();
    expect([asked, at("made1"), history.length]).toEqual([[], true, places]);
  });

  it("stores what was typed in it before it was replaced", async () => {
    await first(() => type("memo", "late"));
    await second();
    await answer();
    expect(sent.slice(1)).toEqual([["lead.update", { id: "made1", memo: "late" }]]);
    expect([asked, box("name").value, box("memo").value]).toEqual([[question], "Second", ""]);
  });

  it("is not taken for the form of the record when something in it is refused", async () => {
    await first(() => type("memo", "late"));
    refuse = "lead.memo is too short";
    unread = [];
    await answer();
    // Until the record is read there is no form: one that looks new would make a second record.
    expect([at("made1"), container.querySelector(".record")]).toEqual([true, null]);
  });

  it.each(["first", "second"])("waits for the form that is saving too, the %s first", async (w) => {
    await first();
    await second();
    await ctrlS();
    await type("memo", "more");
    const [one, two] = held!;
    held = null;
    await act(async () => (w === "first" ? one : two)!());
    await settle();
    expect([at("made1"), box("name").value, box("memo").value]).toEqual([false, "Second", "more"]);
    await act(async () => (w === "first" ? two : one)!());
    await settle();
    expect(asked).toEqual([]);
    expect(tables.lead!.slice(1)).toMatchObject([
      { name: "First" },
      { name: "Second", memo: "more" },
    ]);
  });

  it.each([
    ["refused", "lead.name is taken", ""],
    ["sent for approval", "", "plan1"],
  ])("leaves the other form alone when it is %s", async (_what, no, asks) => {
    refuse = no;
    plan = asks;
    proposed = ["create"];
    await first();
    await second();
    await answer();
    expect([asked, box("name").value, said.length]).toEqual([[], "Second", 1]);
    expect(container.querySelector(".record [role=alert]")).toBeNull();
  });

  it("makes the lines of a copy, and opens the line that was asked for in no other form", async () => {
    await begin("quote?view=list&id=q1");
    await press(container.querySelector<HTMLElement>('.record [aria-label="More actions"]')!);
    await press(named("Duplicate", '[role="menuitem"]'));
    held = [];
    await click("Add a line");
    await press(named("New"));
    await second();
    await answer();
    const lines = () => document.querySelector('.lines-sheet, [id^="ln-quote_line-new-"]');
    expect([asked, box("name").value, lines()]).toEqual([[question], "Second", null]);
    await ctrlS();
    expect([at("made2"), lines()]).toEqual([true, null]);
    expect(sent.map(([command]) => command)).toEqual([
      "quote.create",
      "quote_line.bulk_create",
      "quote.create",
    ]);
  });
});

describe("the groups of a new record once it is made", () => {
  const groups = () =>
    [...container.querySelectorAll<HTMLElement>(".fsec-head button")].map(
      (b) => `${b.firstChild!.nextSibling!.textContent} ${b.getAttribute("aria-expanded")}`,
    );
  const start = async () => {
    await open(site, "new");
    await type("name", "Roof");
    await type("city", "Oslo");
    expect(groups().every((g) => g.endsWith("true"))).toBe(true);
    held = [];
  };
  const shown = (who: boolean, plan: boolean) => [
    "Main true",
    "Place true",
    `Who ${who}`,
    `Plan ${plan}`,
  ];

  it("fold when they are empty, as when the record is opened", async () => {
    await start();
    await ctrlS();
    await answer();
    expect(groups()).toEqual(shown(false, false));
    await open(site, "made0");
    expect(groups()).toEqual(shown(false, false));
  });

  it("stay open around the focus, and then until the record is left", async () => {
    await start();
    await act(async () => box("owner_id").focus());
    await ctrlS();
    await answer();
    expect([groups(), document.activeElement]).toEqual([shown(true, false), box("owner_id")]);
    await act(async () => box("name").focus());
    await type("memo", "call");
    await ctrlS();
    expect(groups()).toEqual(shown(true, false));
  });

  it("stay open when something could not be saved", async () => {
    await start();
    await ctrlS();
    await type("memo", "late");
    refuse = "site.memo is too short";
    await answer();
    expect(groups()).toEqual(shown(true, true));
  });

  it("stay open under a dialog, which is opened from one of them", async () => {
    await start();
    await ctrlS();
    await createFrom(box("owner_id"));
    await type("name", "Delta");
    await answer();
    expect([dialogOpen(), box("name").value, groups()]).toEqual([true, "Delta", shown(true, true)]);
  });

  it("stay open around a record that is being made in a picker", async () => {
    await start();
    await ctrlS();
    await type("owner_id", "Nobody");
    await act(async () =>
      [...document.querySelectorAll('.rp-pop [role="option"]')]
        .find((o) => o.textContent!.startsWith("Create “"))!
        .dispatchEvent(new MouseEvent("mousedown", { bubbles: true, cancelable: true })),
    );
    await settle();
    const [made, person] = held!;
    held = null;
    await act(async () => made!());
    await settle();
    expect(groups()).toEqual(shown(true, false));
    await act(async () => person!());
    await settle();
    expect(box("owner_id").value).toBe("Nobody");
  });

  it.each(["is on its way", "failed"])("stay open around a file that %s", async (what) => {
    let failed = () => {};
    vi.stubGlobal(
      "XMLHttpRequest",
      class {
        upload = {};
        onerror = () => {};
        open() {}
        setRequestHeader() {}
        abort() {}
        send() {
          failed = () => this.onerror();
        }
      },
    );
    await start();
    const input = container.querySelector<HTMLInputElement>(".record input[type=file]")!;
    Object.defineProperty(input, "files", { value: [new File(["x"], "plan.txt")] });
    await act(async () => input.dispatchEvent(new Event("change", { bubbles: true })));
    if (what === "failed") await act(async () => failed());
    await ctrlS();
    await answer();
    expect(groups()).toEqual(shown(false, true));
  });

  it("do not fold at a later save, when one of them was emptied", async () => {
    tables.site = [{ id: "s1", name: "Roof", city: "Oslo" }];
    await open(site, "s1");
    await type("city", "");
    await ctrlS();
    expect(groups()[1]).toBe("Place true");
  });
});
