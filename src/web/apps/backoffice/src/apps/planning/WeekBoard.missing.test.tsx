// @vitest-environment jsdom
// The week plan when the shifts or the employees could not be loaded, or are more than one request
// returns: it says what is missing, and nothing says "0" or "none" that isn't known.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import de from "../../../locales/de/messages.json";
import type { FieldMeta, ModelMeta, Row, ServerFilter } from "../../api.ts";
import { DataProvider, useData } from "../../data.tsx";
import type { ModelPageProps } from "../../extensions.ts";
import { WeekBoard } from "./WeekBoard.tsx";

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
const modelOf = (name: string, extra: Partial<ModelMeta>): ModelMeta => ({
  name,
  description: "",
  can_create: true,
  can_update: true,
  can_delete: true,
  fields: [field("name", { required: true })],
  actions: [],
  ...extra,
});
const SHIFTS = modelOf("planning_shift", {
  labels: { en: "Shift", de: "Schicht" },
  plural_labels: { de: "Schichten" },
  fields: [
    field("name", { required: true }),
    field("state", { kind: "select", options: ["open", "published", "confirmed"] }),
  ],
  actions: [{ id: "planning_shift.publish", description: "", needs_approval: false }],
});
const EMPLOYEES = modelOf("hr_employee", {
  labels: { en: "Employee", de: "Mitarbeiter" },
  plural_labels: { de: "Mitarbeiter" },
});

const WEEK1 = "2027-03-08";
const WEEK2 = "2027-03-15";
type Kind = "shifts" | "people";
type Asked = { kind: Kind; from: string; answer: () => Promise<void> };
let db: { shifts: Row[]; people: Row[] };
/** What fails now, and with which status. */
let failing: Partial<Record<Kind, number>>;
/** While true, the board's answers wait in `waiting` until the test gives them. */
let hold: boolean;
let waiting: Asked[];
let asked: Kind[];
let published: string[];
let total: Partial<Record<Kind, number>>;
const REASON = "The database is resting";

const shift = (id: string, work_date: string, employee_id: string | null, state = "open"): Row => ({
  id,
  name: `Shift ${id}`,
  work_date,
  employee_id,
  state,
  start_minute: 480,
  end_minute: 960,
});
const server = (url: unknown, init?: RequestInit): Promise<Response> => {
  const [, model, verb] = /\/api\/(\w+)\/(\w+)/.exec(String(url))!;
  const body = JSON.parse(String(init?.body ?? "{}")) as {
    id?: string;
    filter?: ServerFilter[];
    limit?: number;
  };
  if (verb === "publish") {
    published.push(body.id!);
    db.shifts = db.shifts.map((s) => (s.id === body.id ? { ...s, state: "published" } : s));
    return Promise.resolve(Response.json({ value: {}, denied: [] }));
  }
  const people = model === "hr_employee";
  // The names of records (the shared store) are read without a filter: not what is tested here.
  if (!body.filter)
    return Promise.resolve(
      Response.json({ value: { rows: people ? db.people : [], total: 0 }, denied: [] }),
    );
  const kind: Kind = people ? "people" : "shifts";
  asked.push(kind);
  const status = failing[kind];
  const from = String(body.filter.find((f) => f.op === "gte")?.value ?? "");
  const to = String(body.filter.find((f) => f.op === "lte")?.value ?? "");
  const all = people
    ? db.people
    : db.shifts.filter((s) => String(s.work_date) >= from && String(s.work_date) <= to);
  const value = { rows: all.slice(0, body.limit), total: total[kind] ?? all.length };
  const reply = () =>
    status ? Response.json({ error: REASON }, { status }) : Response.json({ value, denied: [] });
  if (!hold) return Promise.resolve(reply());
  return new Promise((resolve) => {
    waiting.push({ kind, from, answer: () => act(async () => resolve(reply())) });
  });
};

let host: HTMLDivElement;
let root: Root;
let data: ReturnType<typeof useData>;
const notify = vi.fn();
const go = vi.fn();
const Data = () => {
  data = useData();
  return null;
};
const settle = async () => {
  for (let i = 0; i < 5; i++) await act(async () => new Promise((r) => setTimeout(r, 0)));
};
async function show(week = WEEK1, mayListPeople = true) {
  const modules = [
    { id: "planning", name: "Planning", models: [SHIFTS] },
    ...(mayListPeople ? [{ id: "hr", name: "HR", models: [EMPLOYEES] }] : []),
  ];
  // The same list each time, as in the app: a new one makes everything be read again.
  shown = shown?.length === modules.length ? shown : modules;
  const props = { app: { id: "planning" }, route: { week }, go, model: SHIFTS };
  await act(async () =>
    root.render(
      <DataProvider
        token="t"
        modules={shown as never}
        apps={[]}
        notify={notify}
        confirm={async () => true}
        linkFor={() => null}
      >
        <Data />
        <WeekBoard {...(props as unknown as ModelPageProps)} />
      </DataProvider>,
    ),
  );
  await settle();
}
let shown: unknown[] | undefined;

/** Gives the waiting answer of one request, the oldest first. */
const answer = async (kind: Kind, from?: string) => {
  const at = waiting.findIndex((w) => w.kind === kind && (!from || w.from === from));
  await waiting.splice(at, 1)[0]!.answer();
  await settle();
};
const again = async () => {
  await act(async () => data.refreshAll());
  await settle();
};
const alert = () => host.querySelector("[role=alert]")?.textContent ?? "";
const summary = () => host.querySelector(".pl-title .hint")?.textContent ?? "";
const names = () => [...host.querySelectorAll("tbody th")].slice(1).map((x) => x.textContent);
const chips = () => [...host.querySelectorAll(".pl-shift-name")].map((x) => x.textContent);
const button = (label: string | RegExp, within: ParentNode = document) =>
  [...within.querySelectorAll("button")].find((b) =>
    typeof label === "string" ? b.textContent?.trim() === label : label.test(b.textContent ?? ""),
  );
const press = async (label: string | RegExp, within?: ParentNode) => {
  await act(async () => button(label, within)!.click());
  await settle();
};
const publishButton = () => button(/^(Publish week|Week published)/)!;
const phone = () =>
  vi.stubGlobal("matchMedia", (q: string) => ({
    matches: q.includes("max-width"),
    addEventListener() {},
    removeEventListener() {},
  }));
/** The shifts are missing: the reason, and no count, no empty cell or day and nothing to publish. */
const expectNoShifts = () => {
  expect(alert()).toContain("Could not load records");
  expect(alert()).toContain(`Shifts: ${REASON}`);
  expect(button("Try again")).toBeDefined();
  expect(host.textContent).not.toMatch(/\b0 (shifts|open|not published)|No shifts/);
  expect(host.querySelectorAll(".pl-add, .pl-day-head button")).toHaveLength(0);
  expect(publishButton().textContent).toBe("Publish week");
  expect(publishButton().disabled).toBe(true);
};

beforeEach(async () => {
  provideCatalogue("en", {});
  provideCatalogue("de", de);
  await setLanguage("en", false);
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(new Date("2027-03-10T09:30:00Z"));
  vi.stubGlobal("fetch", vi.fn(server));
  db = {
    shifts: [
      shift("a", "2027-03-08", "anna"),
      shift("o", "2027-03-09", null),
      shift("n", "2027-03-16", "ben"),
    ],
    people: [
      { id: "anna", name: "Anna" },
      { id: "ben", name: "Ben" },
      { id: "cara", name: "Cara" },
    ],
  };
  failing = {};
  hold = false;
  waiting = [];
  asked = [];
  published = [];
  total = {};
  shown = undefined;
  notify.mockClear();
  go.mockClear();
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  await setLanguage("en", false);
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("a week that loads", () => {
  it("shows everybody, counts the shifts and says nothing else", async () => {
    await show();
    expect(names()).toEqual(["Anna", "Ben", "Cara"]);
    expect(chips()).toEqual(["Shift o", "Shift a"]);
    expect(summary()).toBe("2 shifts · 1 open · 2 not published");
    expect(host.querySelectorAll(".pl-add")).toHaveLength(28);
    expect(alert()).toBe("");
    expect(asked.sort()).toEqual(["people", "shifts"]);
  });

  it("does not ask for the employees again after a write", async () => {
    await show();
    await act(async () => void (await data.run("planning_shift.publish", { id: "a" })));
    await settle();
    expect(asked.filter((k) => k === "people")).toHaveLength(1);
    expect(asked.filter((k) => k === "shifts")).toHaveLength(2);
  });

  it("says on a phone which days have no shifts", async () => {
    phone();
    await show();
    expect(host.querySelectorAll(".pl-none")).toHaveLength(5);
  });
});

describe("the employees can't be loaded", () => {
  it("says so, keeps the shifts, and shows everybody after Try again", async () => {
    failing = { people: 500 };
    await show();
    expect(alert()).toContain("Could not load records");
    expect(alert()).toContain(`Employees: ${REASON}`);
    expect(alert()).not.toContain("Shifts:");
    expect(names()).toEqual(["Anna"]);
    expect(summary()).toBe("2 shifts · 1 open · 2 not published");
    // In vain, then again.
    await press("Try again");
    expect(alert()).toContain(`Employees: ${REASON}`);
    failing = {};
    await press("Try again");
    expect(alert()).toBe("");
    expect(names()).toEqual(["Anna", "Ben", "Cara"]);
    expect(document.activeElement).toBe(host.querySelector("h1"));
  });

  it("asks again by itself with everything else, until they are there", async () => {
    failing = { people: 500 };
    await show();
    failing = {};
    await again();
    expect(alert()).toBe("");
    expect(names()).toEqual(["Anna", "Ben", "Cara"]);
  });

  it("keeps saying it in another week", async () => {
    failing = { people: 500 };
    await show();
    await show(WEEK2);
    expect(alert()).toContain(`Employees: ${REASON}`);
    expect(names()).toEqual(["Ben"]);
  });

  it("publishes the week, because every shift is there", async () => {
    failing = { people: 500 };
    await show();
    await press("Publish week (2)");
    await press("Publish", document.querySelector("[role=alertdialog]")!);
    expect(published).toEqual(["a", "o"]);
    expect(notify.mock.calls).toEqual([["2 shifts published", "ok"]]);
    expect(publishButton().textContent).toBe("Week published");
    expect(alert()).toContain(`Employees: ${REASON}`);
  });

  it("says nothing on a phone, where nobody is missing", async () => {
    phone();
    failing = { people: 500 };
    await show();
    expect(alert()).toBe("");
    expect(chips()).toEqual(["Shift a", "Shift o"]);
  });
});

describe("a person who may not list employees", () => {
  it("is not asked for them and gets no error", async () => {
    await show(WEEK1, false);
    expect(asked).toEqual(["shifts"]);
    expect(alert()).toBe("");
    expect(chips()).toHaveLength(2);
  });

  it.each([403, 404])("gets no error when the server refuses (%i)", async (status) => {
    failing = { people: status };
    await show();
    expect(alert()).toBe("");
    expect(button("Try again")).toBeUndefined();
    expect(names()).toEqual(["Anna"]);
    // It is an answer: not asked again with each write.
    await again();
    expect(asked.filter((k) => k === "people")).toHaveLength(1);
  });
});

describe("the shifts can't be loaded", () => {
  it.each(["computer", "phone"])("says so on the first load, on a %s", async (on) => {
    if (on === "phone") phone();
    failing = { shifts: 500 };
    await show();
    expectNoShifts();
    failing = {};
    await press("Try again");
    expect(alert()).toBe("");
    expect(chips()).toHaveLength(2);
    expect(summary()).toBe("2 shifts · 1 open · 2 not published");
  });

  it("says so in another week, and not in one that loads", async () => {
    await show();
    failing = { shifts: 500 };
    await show(WEEK2);
    expectNoShifts();
    failing = {};
    await show(WEEK1);
    expect(alert()).toBe("");
    expect(chips()).toHaveLength(2);
  });

  it("says so after a write and after coming back", async () => {
    await show();
    failing = { shifts: 500 };
    await act(async () => void (await data.run("planning_shift.publish", { id: "a" })));
    await settle();
    expectNoShifts();
    await again();
    expectNoShifts();
    failing = {};
    await again();
    expect(summary()).toBe("2 shifts · 1 open · 1 not published");
  });

  it("still lets the person plan a shift in the form and leave the week", async () => {
    failing = { shifts: 500 };
    await show();
    await press("New shift");
    expect(go).toHaveBeenLastCalledWith(expect.objectContaining({ id: "new" }));
    await act(async () =>
      host.querySelector<HTMLButtonElement>('[aria-label="Next week"]')!.click(),
    );
    expect(go.mock.calls.at(-1)![0]).toMatchObject({ week: WEEK2 });
  });

  it("says it in the language of obop, also after a switch", async () => {
    failing = { shifts: 500, people: 500 };
    await show();
    expect(alert()).toContain(`Shifts: ${REASON}`);
    expect(alert()).toContain(`Employees: ${REASON}`);
    await act(async () => setLanguage("de", false));
    await show();
    expect(alert()).toContain("Datensätze konnten nicht geladen werden");
    expect(alert()).toContain(`Schichten: ${REASON}`);
    expect(alert()).toContain(`Mitarbeiter: ${REASON}`);
  });
});

describe("answers late and in another order", () => {
  it("does not say that a day has no shifts while they load", async () => {
    phone();
    hold = true;
    await show();
    expect(summary()).toBe("Loading");
    expect(host.textContent).not.toContain("No shifts");
    await answer("shifts");
    expect(host.querySelectorAll(".pl-none")).toHaveLength(5);
  });

  it("drops the late failure of a week that was left", async () => {
    hold = true;
    failing = { shifts: 500 };
    await show(WEEK1);
    failing = {};
    await show(WEEK2);
    await show(WEEK1);
    // The three are answered last first: the failure of the first visit comes at the end.
    waiting.reverse();
    await answer("shifts", WEEK1);
    await answer("shifts", WEEK2);
    await answer("shifts", WEEK1);
    expect(alert()).toBe("");
    expect(chips()).toHaveLength(2);
  });

  it("drops the late answer of a week that was left for one that fails", async () => {
    hold = true;
    await show(WEEK1);
    failing = { shifts: 500 };
    await show(WEEK2);
    await answer("shifts", WEEK2);
    await answer("shifts", WEEK1);
    expectNoShifts();
  });

  it("takes the last answer when Try again is pressed twice", async () => {
    failing = { people: 500 };
    await show();
    hold = true;
    await press("Try again");
    failing = {};
    await press("Try again");
    const [first, second] = waiting.filter((w) => w.kind === "people");
    await second!.answer();
    await first!.answer();
    await settle();
    expect(alert()).toBe("");
    expect(names()).toContain("Cara");
  });

  it("says one failure after the other", async () => {
    failing = { people: 500 };
    await show();
    failing = { shifts: 500 };
    await press("Try again");
    expectNoShifts();
    expect(alert()).not.toContain("Employees:");
    failing = { people: 500 };
    await press("Try again");
    // The employees were there: they are not asked for again.
    expect(alert()).toBe("");
    expect(names()).toEqual(["Anna", "Ben", "Cara"]);
  });
});

describe("publishing while something changes", () => {
  it("asks about the shifts that were on the screen, also when the week can't be read again", async () => {
    await show();
    await press("Publish week (2)");
    const dialog = () => document.querySelector("[role=alertdialog]")!;
    failing = { shifts: 500 };
    await again();
    expect(dialog().textContent).toContain("Publish 2 shifts of this week?");
    await press("Publish", dialog());
    expect(published).toEqual(["a", "o"]);
    expect(notify.mock.calls).toEqual([["2 shifts published", "ok"]]);
    expectNoShifts();
  });

  it("leaves out a shift that a colleague published while the question was open", async () => {
    await show();
    await press("Publish week (2)");
    db.shifts = db.shifts.map((s) => (s.id === "a" ? { ...s, state: "published" } : s));
    await again();
    const dialog = document.querySelector("[role=alertdialog]")!;
    expect(dialog.textContent).toContain("Publish 1 shift of this week?");
    await press("Publish", dialog);
    expect(published).toEqual(["o"]);
  });
});

describe("more than one request returns", () => {
  beforeEach(() => {
    db.shifts = Array.from({ length: 2003 }, (_, i) =>
      shift(`s${i}`, i < 1999 ? "2027-03-08" : "2027-03-14", null, i < 1998 ? "published" : "open"),
    );
  });

  it("does not call a week published when only a part of it is", async () => {
    await show();
    expect(summary()).toBe("Showing the first 2,000 of 2,003 records in this period.");
    await press("Publish week (2)");
    await press("Publish", document.querySelector("[role=alertdialog]")!);
    expect(published).toHaveLength(2);
    expect(db.shifts.filter((s) => s.state === "open")).toHaveLength(3);
    expect(publishButton().textContent).toBe("Publish week");
    expect(summary()).toBe("Showing the first 2,000 of 2,003 records in this period.");
  }, 60_000);

  it("does not say on a phone that a day has no shifts", async () => {
    phone();
    db.shifts = db.shifts.map((s) => ({ ...s, work_date: "2027-03-08" }));
    await show();
    expect(host.textContent).not.toContain("No shifts");
  }, 60_000);

  it("says when not every employee has a row", async () => {
    db.shifts = [];
    db.people = Array.from({ length: 503 }, (_, i) => ({ id: `p${i}`, name: `Person ${i}` }));
    await show();
    expect(names()).toHaveLength(500);
    // Above the rows: below 500 of them nobody would see it.
    expect(
      host.querySelector(".pl-scroll")!.previousElementSibling!.previousElementSibling!.textContent,
    ).toBe("Employees: Showing 500 of 503.");
    expect(alert()).toBe("");
  }, 60_000);
});
