// @vitest-environment jsdom
// The calendar when one of the requests behind it fails or is slow: what is missing is said, what did
// load stays, no day is called empty before its records are there, and the arrows always work.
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
const task = modelOf("projects_task", [
  field("due_on", { kind: "date" }),
  field("state", { kind: "select", options: ["open", "cancelled"] }),
]);
const booking = modelOf("appointments_appointment", [
  field("day", { kind: "date", required: true }),
  field("start_minute", { kind: "number", ui: { display: "time_of_day" } }),
  field("end_minute", { kind: "number", ui: { display: "time_of_day" } }),
]);
booking.ui = { calendar: { start: "day" } };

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
  appointments_appointment: [
    { id: "p", name: "Fitting", day: "2027-03-10", start_minute: 540, end_minute: 600 },
    { id: "q", name: "Repair", day: "2027-03-17", start_minute: 540, end_minute: 600 },
  ],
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
/** How many records the server says start in the range, when more than it sends. */
let mainTotal: number | undefined;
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
  const total = (kind === "earlier" ? earlierTotal : kind === "main" && mainTotal) || rows.length;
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
/**
 * Moves the clock on. `setTimeout` is faked, so the view's wait ends only when a test moves the
 * clock that far, and never because the machine is slow.
 */
const advance = (ms: number) =>
  act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });
/** Lets the answers that are there be shown; the clock stands still. */
const settle = async () => {
  for (let i = 0; i < 5; i++) await advance(0);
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
      (e) => /Anna|Ben|Cara|Dan|Fair|Talk|Report|Fitting|Repair/.exec(e.textContent!)?.[0],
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
/** The message stands where the days were, and the bar is there. */
const expectFailed = () => {
  expect(alert()?.textContent).toContain("Could not load the calendar");
  expect(alert()?.textContent).toContain(REASON);
  expect(container.querySelector(DAYS)).toBeNull();
  expect(container.querySelector(".cal-legend, .calendar > .hint")).toBeNull();
  for (const label of ["Previous", "Today", "Next", "Month", "Week", "Try again"])
    expect(button(label)).toBeDefined();
};
const DAYS = ".monthgrid, .weeklist, .tg";
const busy = () => container.querySelector(DAYS)?.getAttribute("aria-busy") === "true";
const signs = () => container.querySelectorAll(".cal-wait").length;
const said = () => container.querySelector(".viewbar [role=status]")?.textContent;
/** Shorter than a wait that is worth a sign. */
const moment = () => advance(250);
/** Longer than a wait that is not worth a sign. */
const long = () => advance(350);
/** Gives all that wait, the oldest first. */
const answerAll = async () => {
  hold = false;
  for (const w of waiting.splice(0)) await w.answer();
  await settle();
};
/** Runs `f` with the days that were brought into view. */
const scrolling = async (f: (days: (string | null)[]) => Promise<void>) => {
  const days: (string | null)[] = [];
  Element.prototype.scrollIntoView = function (this: Element) {
    days.push(this.getAttribute("data-day"));
  };
  try {
    await f(days);
  } finally {
    delete (Element.prototype as Partial<Element>).scrollIntoView;
  }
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
  vi.useFakeTimers({ toFake: ["Date", "setTimeout", "clearTimeout"] });
  vi.setSystemTime(new Date("2027-03-10T09:30:00Z"));
  vi.stubGlobal("fetch", vi.fn(server));
  failing = [];
  hold = false;
  waiting = [];
  asked = [];
  mainTotal = undefined;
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
    expectFailed();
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

describe("a month or week that cannot be loaded", () => {
  it("keeps the bar in the month, and the arrows go back to the month that works", async () => {
    await show();
    failing = ["main"];
    button("Next").focus();
    await press("Next");
    expect(heading()).toBe("April 2027");
    expectFailed();
    expect(document.activeElement).toBe(button("Next"));
    failing = [];
    await press("Previous");
    expect(heading()).toBe("March 2027");
    expect(alert()).toBeNull();
    expect(names()).toEqual(["Anna", "Ben", "Cara"]);
  });

  it("keeps the bar in a week with times, and Today and Month work", async () => {
    await show(booking);
    expect(names()).toEqual(["Fitting"]);
    failing = ["main"];
    await press("Next");
    expectFailed();
    failing = [];
    await press("Today");
    expect(alert()).toBeNull();
    expect(names()).toEqual(["Fitting"]);
    failing = ["main"];
    await press("Next");
    failing = [];
    await press("Month");
    expect(names()).toEqual(["Fitting", "Repair"]);
  });

  it.each(["Month", "Week"])("keeps the bar on a phone (%s)", async (scale) => {
    phone();
    failing = ["main"];
    await show();
    await press(scale);
    expectFailed();
    failing = [];
    await press("Next");
    expect(alert()).toBeNull();
    expect(container.querySelector(DAYS)).not.toBeNull();
  });

  it("says nothing of it in another month, nor on coming back, until that one has answered", async () => {
    failing = ["main"];
    await show();
    expectFailed();
    failing = [];
    hold = true;
    await press("Next");
    expect(alert()).toBeNull();
    expect(busy()).toBe(true);
    await press("Previous");
    expect(alert()).toBeNull();
    expect(busy()).toBe(true);
    await answerAll();
    expect(names()).toEqual(["Anna", "Ben", "Cara"]);
  });

  it("loads with Try again, once in vain, and the focus goes to the heading", async () => {
    failing = ["main"];
    await show();
    button("Try again").focus();
    await press("Try again");
    expectFailed();
    expect(document.activeElement).toBe(container.querySelector(".calhead"));
    failing = [];
    hold = true;
    await press("Try again");
    expect(alert()).toBeNull();
    await long();
    expect(signs()).toBe(42);
    await answerAll();
    expect(signs()).toBe(0);
    expect(names()).toEqual(["Anna", "Ben", "Cara"]);
    expect(document.activeElement).toBe(container.querySelector(".calhead"));
  });

  it("keeps the message while it is read again behind it", async () => {
    failing = ["main"];
    await show();
    hold = true;
    failing = [];
    await act(async () => data.refreshAll());
    await long();
    expectFailed();
    await answerAll();
    expect(names()).toEqual(["Anna", "Ben", "Cara"]);
  });
});

describe("a month or week that is still loading", () => {
  it("shows a sign in each day of the month only after a moment, and offers no day", async () => {
    const made = vi.fn();
    hold = true;
    await show(leave, { newWith: made });
    expect(busy()).toBe(true);
    await moment();
    expect(signs()).toBe(0);
    expect(said()).toBe("");
    const day = () => container.querySelector<HTMLButtonElement>(".daycell.today .daynum")!;
    expect(day().disabled).toBe(true);
    await act(async () => day().click());
    expect(made).not.toHaveBeenCalled();
    await advance(100); // 350 in all, as long() is
    expect(signs()).toBe(42);
    expect(said()).toBe("Loading");
    expect(day().disabled).toBe(true);
    await answerAll();
    expect([busy(), signs(), said()]).toEqual([false, 0, ""]);
    await act(async () => day().click());
    expect(made).toHaveBeenCalledOnce();
  });

  it("does so in a week with times", async () => {
    const made = vi.fn();
    Object.assign(HTMLElement.prototype, { setPointerCapture() {} });
    const pressDay = () =>
      act(async () => {
        const init = { bubbles: true, button: 0 };
        container.querySelector(".tg-day")!.dispatchEvent(new MouseEvent("pointerdown", init));
        container.querySelector(".tg-body")!.dispatchEvent(new MouseEvent("pointerup", init));
      });
    try {
      hold = true;
      await show(booking, { newWith: made });
      expect(busy()).toBe(true);
      await pressDay();
      expect(made).not.toHaveBeenCalled();
      await long();
      expect(signs()).toBe(7);
      await answerAll();
      expect([busy(), signs()]).toEqual([false, 0]);
      expect(names()).toEqual(["Fitting"]);
      await pressDay();
      expect(made).toHaveBeenCalledOnce();
    } finally {
      delete (HTMLElement.prototype as { setPointerCapture?: unknown }).setPointerCapture;
    }
  });

  it("does not call a day empty in the week of a phone", async () => {
    phone();
    await show(task);
    expect(container.textContent).toContain("Nothing planned");
    hold = true;
    await press("Next");
    expect(container.textContent).not.toContain("Nothing planned");
    await long();
    expect(signs()).toBe(7);
    await answerAll();
    expect(container.textContent!.match(/Nothing planned/g)).toHaveLength(7);
    expect(signs()).toBe(0);
  });

  it("counts nothing in the month of a phone", async () => {
    phone();
    const labels = () =>
      [...container.querySelectorAll(".daybtn")].map((b) => b.getAttribute("aria-label")).join();
    await show();
    await press("Month");
    expect(labels()).toContain("1 record");
    hold = true;
    await press("Next");
    expect(labels()).not.toMatch(/\d records?/);
    await answerAll();
    expect(labels()).toContain("0 records");
  });

  it("does not show the counts of the month before", async () => {
    const rows = ROWS.projects_task!;
    ROWS.projects_task = [
      ...rows,
      { id: "x", name: "Gone", due_on: "2027-03-12", state: "cancelled" },
    ];
    mainTotal = 6000;
    try {
      await show(task);
      expect(container.textContent).toContain("Showing the first 2 of 6,000");
      expect(container.querySelector(".cal-gone")!.textContent).toBe("Show cancelled (1)");
      await act(async () => container.querySelector<HTMLInputElement>(".cal-gone input")!.click());
      hold = true;
      await press("Next");
      expect(container.textContent).not.toContain("Showing the first");
      expect(container.querySelector(".cal-gone")!.textContent).toBe("Show cancelled (…)");
      await press("Previous");
      expect(container.textContent).toContain("Showing the first 2 of 6,000");
    } finally {
      ROWS.projects_task = rows;
    }
  });

  it("does not show the missing records of the month before", async () => {
    failing = ["earlier"];
    await show();
    expectMissing();
    hold = true;
    await press("Next");
    expect(alert()).toBeNull();
    await answerAll();
    expectMissing();
  });

  it("drops the records of another search once the wait is long", async () => {
    await show();
    hold = true;
    const filter = [{ field: "name", op: "eq", value: "Ben" }] as ServerFilter[];
    await show(leave, { server: { filter, order: [] } });
    expect(busy()).toBe(true);
    await moment();
    expect(names()).toEqual(["Anna", "Ben", "Cara"]);
    await advance(100); // 350 in all, as long() is
    expect(names()).toEqual([]);
    await answerAll();
    expect(names()).toEqual(["Ben"]);
  });
});

describe("another date field", () => {
  it("has its own answer, and its own failure", async () => {
    await show();
    const choose = (value: string) =>
      act(async () => {
        const select = container.querySelector<HTMLSelectElement>(".viewbar select")!;
        select.value = value;
        select.dispatchEvent(new Event("change", { bubbles: true }));
      });
    hold = true;
    await choose("end_on");
    expect(busy()).toBe(true);
    expect(container.textContent).not.toContain("not shown");
    failing = ["main", "earlier"];
    await answerAll();
    await choose("start_on");
    await settle();
    failing = [];
    await choose("end_on");
    await settle();
    expect(alert()).toBeNull();
    expect(names()).toEqual(["Ben"]);
    expect(container.textContent).toContain("2 records have no end on and are not shown.");
  });
});

describe("what is known already", () => {
  it("stays without a sign while the same month is read again", async () => {
    await show();
    hold = true;
    await act(async () => data.refreshAll());
    await long();
    expect(names()).toEqual(["Anna", "Ben", "Cara"]);
    expect([busy(), signs(), said()]).toEqual([false, 0, ""]);
    expect(button("New record on Wednesday, March 10, 2027").hasAttribute("disabled")).toBe(false);
    await answerAll();
    expect(names()).toEqual(["Anna", "Ben", "Cara"]);
  });

  it("is shown at once in a week of the month that was loaded", async () => {
    await show();
    hold = true;
    await press("Week");
    await long();
    expect(names()).toEqual(["Anna", "Ben", "Cara"]);
    expect([busy(), signs()]).toEqual([false, 0]);
    await answerAll();
  });

  it("is not enough for a week when the month had more records than it could hold", async () => {
    mainTotal = 6000;
    await show();
    hold = true;
    await press("Week");
    expect(busy()).toBe(true);
    await answerAll();
    expect(busy()).toBe(false);
  });

  it("shows the right month when two are asked for quickly and answer in the wrong order", async () => {
    await show(task);
    hold = true;
    await press("Next");
    await press("Next");
    const [april, may] = [waiting.slice(0, 2), waiting.slice(2)];
    for (const w of may) await w.answer();
    expect(heading()).toBe("May 2027");
    expect(busy()).toBe(false);
    failing = ["main"];
    for (const w of april) await w.answer();
    expect(busy()).toBe(false);
    expect(alert()).toBeNull();
  });
});

describe("the week list of a phone is brought to a day", () => {
  it("only once the records are there, also after a failure and Try again, and once", async () => {
    phone();
    await scrolling(async (days) => {
      failing = ["main"];
      await show();
      expect(days).toEqual([]);
      failing = [];
      hold = true;
      await press("Try again");
      await long();
      expect(days).toEqual([]);
      await answerAll();
      expect(days).toEqual(["2027-03-10"]);
      await act(async () => data.refreshAll());
      await settle();
      expect(days).toEqual(["2027-03-10"]);
    });
  });

  it("again on coming back from a week that failed", async () => {
    phone();
    await scrolling(async (days) => {
      await show();
      failing = ["main"];
      await press("Next");
      failing = [];
      await press("Previous");
      expect(days).toEqual(["2027-03-10", "2027-03-10"]);
    });
  });

  it("and to a day that was tapped in a month that was still loading", async () => {
    phone();
    await scrolling(async (days) => {
      await show();
      await press("Month");
      hold = true;
      await press("Next");
      days.length = 0;
      const tapped = [...container.querySelectorAll<HTMLElement>(".daybtn")].find((b) =>
        b.getAttribute("aria-label")!.includes("April 15"),
      )!;
      await act(async () => tapped.click());
      await settle();
      expect(days).toEqual([]);
      await answerAll();
      expect(days).toEqual(["2027-04-15"]);
    });
  });
});
