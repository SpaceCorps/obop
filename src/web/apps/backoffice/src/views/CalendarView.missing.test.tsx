// @vitest-environment jsdom
// The calendar when one of the requests behind it fails: what is missing is said, and what did load
// stays.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { FieldMeta, ModelMeta, Row, ServerFilter } from "../api.ts";
import { DataProvider, useData } from "../data.tsx";
import { emptyState } from "../query.ts";
import { CalendarView } from "./CalendarView.tsx";
import type { ViewProps } from "./types.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const field = (name: string, extra: Partial<FieldMeta> = {}): FieldMeta => ({
  name,
  kind: "text",
  description: "",
  class: "none",
  personal_data: false,
  required: false,
  ...extra,
});
const modelOf = (name: string, fields: FieldMeta[]): ModelMeta => ({
  name,
  description: "",
  can_create: true,
  can_update: true,
  can_delete: true,
  fields: [field("name", { required: true }), ...fields],
  actions: [],
});
const leave = modelOf("hr_leave_request", [
  field("start_on", { kind: "date" }),
  field("end_on", { kind: "date" }),
]);
const event = modelOf("events_event", [
  field("starts_at", { kind: "datetime" }),
  field("ends_at", { kind: "datetime" }),
]);
const task = modelOf("projects_task", [field("due_on", { kind: "date" })]);

const ROWS: Record<string, Row[]> = {
  // Today is Wednesday 10 March 2027; the month shows 28 February to 10 April.
  hr_leave_request: [
    { id: "a", name: "Anna", start_on: "2027-02-01", end_on: "2027-04-20" },
    { id: "b", name: "Ben", start_on: "2027-03-08", end_on: "2027-03-09" },
    { id: "c", name: "Cara", start_on: "2027-03-10", end_on: null },
    { id: "d", name: "Dan", start_on: "2027-04-13", end_on: "2027-04-14" },
    { id: "u", name: "Undated", start_on: null, end_on: null },
  ],
  events_event: [
    { id: "f", name: "Fair", starts_at: "2027-02-20T08:00:00Z", ends_at: "2027-04-02T18:00:00Z" },
    { id: "g", name: "Talk", starts_at: "2027-03-10T14:00:00Z", ends_at: "2027-03-10T16:00:00Z" },
  ],
  projects_task: [{ id: "t", name: "Report", due_on: "2027-03-11" }],
};

/** The three requests: the records that start in the range, the earlier ones, those without a date. */
type Kind = "main" | "earlier" | "undated";
type Asked = { kind: Kind; from: string; answer: () => Promise<void> };
/** The kinds that fail now. */
let failing: Kind[];
/** While true, answers wait in `waiting` until the test gives them. */
let hold: boolean;
let waiting: Asked[];
let asked: Kind[];
/** How many earlier records the server says there are, when more than it sends. */
let earlierTotal: number | undefined;
const REASON = "The server had a problem";

const passes = (r: Row, f: ServerFilter) => {
  const v = (r[f.field] ?? null) as string | null;
  if (f.op === "is_null") return v === null;
  if (v === null) return false;
  const to = f.value as string;
  return f.op === "gte" ? v >= to : f.op === "lte" ? v <= to : f.op === "lt" ? v < to : v === to;
};
const server = (url: unknown, init?: RequestInit): Promise<Response> => {
  const name = /\/api\/(\w+)/.exec(String(url))![1]!;
  if (!String(url).includes("/search")) return Promise.resolve(Response.json({ value: {} }));
  const { filter } = JSON.parse(String(init?.body)) as { filter: ServerFilter[] };
  const low = filter.find((f) => f.op === "gte");
  const kind: Kind = !low ? "undated" : low.field.startsWith("end") ? "earlier" : "main";
  asked.push(kind);
  const failed = failing.includes(kind);
  const rows = ROWS[name]!.filter((r) => filter.every((f) => passes(r, f)));
  const total = (kind === "earlier" && earlierTotal) || rows.length;
  const reply = () =>
    failed
      ? Response.json({ error: REASON }, { status: 500 })
      : Response.json({ value: { rows, total }, denied: [] });
  if (!hold) return Promise.resolve(reply());
  return new Promise((resolve) => {
    const answer = () => act(async () => resolve(reply()));
    waiting.push({ kind, from: String(low?.value ?? "").slice(0, 10), answer });
  });
};
/** Gives the waiting answer of one request, the oldest first. */
const answer = async (kind: Kind, from?: string) => {
  const at = waiting.findIndex((w) => w.kind === kind && (!from || w.from === from));
  await waiting.splice(at, 1)[0]!.answer();
  await settle();
};

let container: HTMLDivElement;
let root: Root;
let data: ReturnType<typeof useData>;
const Data = () => {
  data = useData();
  return null;
};
const settle = async () => {
  for (let i = 0; i < 5; i++) await act(async () => new Promise((r) => setTimeout(r, 0)));
};
async function show(model: ModelMeta = leave, more: Partial<ViewProps> = {}) {
  const props = {
    model,
    title: "Leave",
    fields: model.fields,
    rows: [],
    server: { filter: [], order: [] },
    state: emptyState(),
    setState: () => {},
    selectedId: "",
    onOpen: () => {},
    canCreate: true,
    canUpdate: true,
    newWith: () => {},
    ...more,
  } as unknown as ViewProps;
  await act(async () =>
    root.render(
      <DataProvider
        token="t"
        modules={[{ id: "hr", name: "HR", models: [model] }]}
        apps={[]}
        notify={() => {}}
        confirm={async () => true}
        linkFor={() => null}
      >
        <Data />
        <CalendarView {...props} />
      </DataProvider>,
    ),
  );
  await settle();
}

const names = () => [
  ...new Set(
    [...container.querySelectorAll(".cal-ev, .tg-ev")].map(
      (e) => /Anna|Ben|Cara|Dan|Fair|Talk|Report/.exec(e.textContent!)?.[0],
    ),
  ),
];
const alert = () => container.querySelector("[role=alert]");
const heading = () => container.querySelector(".calhead")!.textContent;
const button = (label: string) =>
  [...container.querySelectorAll("button")].find(
    (b) => b.textContent === label || b.getAttribute("aria-label") === label,
  )!;
const press = async (label: string) => {
  await act(async () => button(label).click());
  await settle();
};
const expectMissing = () => {
  expect(alert()?.textContent).toContain("Could not load records");
  expect(alert()?.textContent).toContain(REASON);
  expect(button("Try again")).toBeDefined();
};
const phone = () =>
  vi.stubGlobal("matchMedia", (q: string) => ({
    matches: q.includes("max-width"),
    addEventListener() {},
    removeEventListener() {},
  }));

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en");
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(new Date("2027-03-10T09:30:00Z"));
  vi.stubGlobal("fetch", vi.fn(server));
  failing = [];
  hold = false;
  waiting = [];
  asked = [];
  earlierTotal = undefined;
  container = document.body.appendChild(document.createElement("div"));
  root = createRoot(container);
});
afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("the records that began before the shown days cannot be loaded", () => {
  it("says so in the month and in the week, and keeps the others", async () => {
    failing = ["earlier"];
    await show();
    expect(names()).toEqual(["Ben", "Cara"]);
    expectMissing();
    await press("Week");
    expect(names()).toEqual(["Ben", "Cara"]);
    expectMissing();
  });

  it("says so for records with times", async () => {
    failing = ["earlier"];
    await show(event);
    expect(names()).toEqual(["Talk"]);
    expectMissing();
  });

  it("loads them with Try again, and the focus is not lost with the button", async () => {
    failing = ["earlier"];
    await show();
    await press("Try again");
    expectMissing();
    failing = [];
    button("Try again").focus();
    await press("Try again");
    expect(alert()).toBeNull();
    expect(names()).toEqual(["Anna", "Ben", "Cara"]);
    expect(document.activeElement).toBe(container.querySelector(".calhead"));
  });

  it("says so when it happens after a write, and stops when a later answer has them", async () => {
    await show();
    expect(names()).toEqual(["Anna", "Ben", "Cara"]);
    failing = ["earlier"];
    await act(async () => void (await data.run("hr_leave_request.update", { id: "b" })));
    await settle();
    expect(names()).toEqual(["Ben", "Cara"]);
    expectMissing();
    failing = [];
    await act(async () => void (await data.run("hr_leave_request.update", { id: "b" })));
    await settle();
    expect(names()).toEqual(["Anna", "Ben", "Cara"]);
    expect(alert()).toBeNull();
  });

  it("says so in another month, and not in the one that has them", async () => {
    await show();
    failing = ["earlier"];
    await press("Next");
    expect(heading()).toBe("April 2027");
    expect(names()).toEqual(["Dan"]);
    expectMissing();
    failing = [];
    await press("Previous");
    expect(names()).toEqual(["Anna", "Ben", "Cara"]);
    expect(alert()).toBeNull();
  });

  it("does not call a day empty on a phone, and leaves the message in view", async () => {
    phone();
    const scrolled: (string | null)[] = [];
    Element.prototype.scrollIntoView = function (this: Element) {
      scrolled.push(this.getAttribute("data-day"));
    };
    try {
      failing = ["earlier"];
      await show();
      expectMissing();
      expect(container.textContent).not.toContain("Nothing planned");
      expect(scrolled).toEqual([]);
    } finally {
      delete (Element.prototype as Partial<Element>).scrollIntoView;
    }
  });

  it("is forgotten when the search is done in the browser, on all records", async () => {
    failing = ["earlier"];
    await show();
    expectMissing();
    await show(leave, { server: undefined, rows: ROWS.hr_leave_request!.slice(0, 1) });
    expect(names()).toEqual(["Anna"]);
    expect(alert()).toBeNull();
  });
});

describe("answers that come late or in another order", () => {
  it("ignores a failure of a month that was left", async () => {
    await show();
    hold = true;
    failing = ["earlier"];
    await press("Next");
    failing = [];
    await press("Previous");
    await answer("undated");
    await answer("main", "2027-03-28");
    await answer("earlier", "2027-03-28");
    expect(alert()).toBeNull();
    await answer("undated");
    await answer("earlier", "2027-02-28");
    await answer("main", "2027-02-28");
    expect(heading()).toBe("March 2027");
    expect(names()).toEqual(["Anna", "Ben", "Cara"]);
    expect(alert()).toBeNull();
  });

  it("ignores a failed Try again that comes after the answer to a write", async () => {
    failing = ["earlier"];
    await show();
    hold = true;
    await press("Try again");
    failing = [];
    await act(async () => data.refreshAll());
    const [old, now] = [waiting.slice(0, 3), waiting.slice(3)];
    for (const w of now) await w.answer();
    await settle();
    expect(names()).toEqual(["Anna", "Ben", "Cara"]);
    for (const w of old) await w.answer();
    await settle();
    expect(names()).toEqual(["Anna", "Ben", "Cara"]);
    expect(alert()).toBeNull();
  });
});

describe("the other requests", () => {
  it("shows no days at all when the main one fails, and goes from one failure to the other", async () => {
    failing = ["earlier"];
    await show();
    failing = ["main"];
    await act(async () => data.refreshAll());
    await settle();
    expect(container.querySelector(".calendar")).toBeNull();
    expect(container.textContent).toContain("Could not load the calendar");
    failing = ["earlier"];
    await press("Try again");
    expect(names()).toEqual(["Ben", "Cara"]);
    expectMissing();
    failing = [];
    await press("Try again");
    expect(names()).toEqual(["Anna", "Ben", "Cara"]);
    expect(alert()).toBeNull();
  });

  it("says nothing when only the records without a date cannot be counted", async () => {
    failing = ["undated"];
    await show();
    expect(names()).toEqual(["Anna", "Ben", "Cara"]);
    expect(alert()).toBeNull();
  });
});

describe("a day when all goes well", () => {
  it("shows everything, and says how many records have no date", async () => {
    await show();
    expect(names()).toEqual(["Anna", "Ben", "Cara"]);
    expect(alert()).toBeNull();
    expect(container.textContent).toContain("1 record has no start on and is not shown.");
  });

  it("still says that a day is empty, and goes to today, on a phone", async () => {
    phone();
    const scrolled: (string | null)[] = [];
    Element.prototype.scrollIntoView = function (this: Element) {
      scrolled.push(this.getAttribute("data-day"));
    };
    try {
      await show(task);
      expect(container.textContent).toContain("Nothing planned");
      expect(scrolled).toEqual(["2027-03-10"]);
    } finally {
      delete (Element.prototype as Partial<Element>).scrollIntoView;
    }
  });

  it("does not ask for earlier records where a record has no end", async () => {
    failing = ["earlier"];
    await show(task);
    expect(names()).toEqual(["Report"]);
    expect(asked).toEqual(["main", "undated"]);
    expect(alert()).toBeNull();
  });

  it("says that there are more earlier records than one answer holds", async () => {
    earlierTotal = 7000;
    await show();
    expect(container.textContent).toContain("Showing the first 3 of 7,002 records in this period.");
    expect(alert()).toBeNull();
  });
});
