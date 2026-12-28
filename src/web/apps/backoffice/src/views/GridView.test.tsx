// @vitest-environment jsdom
// The week grid adds up every entry of the week, not only the first page the server sends; and it
// takes a person to the line they just added.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import { call, search, type FieldMeta, type ModelMeta, type Row } from "../api.ts";
import { DataProvider } from "../data.tsx";
import { emptyState } from "../query.ts";
import { GridView, weekRows } from "./GridView.tsx";
import type { ViewProps } from "./types.ts";

vi.mock("../api.ts", async (original) => ({
  ...(await original<typeof import("../api.ts")>()),
  search: vi.fn(),
  call: vi.fn(),
}));
// The picker of the line's record: its box, and a choice.
vi.mock("../inputs/RefPicker.tsx", () => ({
  RefPicker: (p: { onChange: (v: unknown) => void }) => (
    <>
      <input aria-label="Search task" />
      {["t1", "t2"].map((id) => (
        <button key={id} type="button" data-pick={id} onClick={() => p.onChange(id)} />
      ))}
    </>
  ),
}));
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const page = (n: number, total: number) => ({
  rows: Array.from({ length: n }, (_, i) => ({ id: `e${i}` })),
  total,
  denied: [],
});

describe("the entries of a week", () => {
  it("are all read before they are added up", async () => {
    vi.mocked(search)
      .mockResolvedValueOnce(page(5000, 6250))
      .mockResolvedValueOnce(page(1250, 6250));
    const r = await weekRows("t", "timesheets_entry", []);
    expect("rows" in r && r.rows.length).toBe(6250);
    expect(vi.mocked(search).mock.calls[1]![2]).toMatchObject({ offset: 5000 });
  });

  it("are not added up when a page cannot be read", async () => {
    vi.mocked(search)
      .mockResolvedValueOnce(page(5000, 6250))
      .mockResolvedValueOnce({ error: "offline", status: 0 });
    expect(await weekRows("t", "timesheets_entry", [])).toMatchObject({ error: "offline" });
  });
});

const field = (name: string, extra: Partial<FieldMeta> = {}): FieldMeta => ({
  name,
  kind: "text",
  description: "",
  class: "none",
  personal_data: false,
  required: false,
  ...extra,
});
const entry: ModelMeta = {
  name: "timesheets_entry",
  description: "",
  can_create: true,
  can_update: true,
  can_delete: true,
  fields: [
    field("task_id", { kind: "ref", to: "project_task", required: true }),
    field("worked_on", { kind: "date", required: true }),
    field("minutes", { kind: "number", required: true }),
    field("state", { kind: "select", options: ["draft", "approved"] }),
    field("worker"),
  ],
  actions: [
    {
      id: "timesheets_entry.submit",
      description: "",
      needs_approval: false,
      field: "state",
      from: "draft",
      to: "approved",
    },
  ],
  access: { own: "worker", sees_all: false },
};

let container: HTMLDivElement;
let root: Root;
const notify = vi.fn();

async function mount(
  rows: Row[] = [],
  model: ModelMeta = entry,
  others: ModelMeta[] = [],
  server?: ViewProps["server"],
  total = 0,
) {
  const props = {
    model,
    title: "Time",
    fields: model.fields,
    rows,
    ...(server ? { server } : {}),
    state: emptyState(),
    setState: () => {},
    onOpen: () => {},
    canCreate: true,
    canUpdate: true,
    total,
  } as unknown as ViewProps;
  await act(async () => {
    root.render(
      <DataProvider
        token="t"
        modules={[{ id: "timesheets", name: "Timesheets", models: [model, ...others] }]}
        apps={[]}
        notify={notify}
        confirm={async () => true}
        linkFor={(name) => `#/x/${name}`}
      >
        <GridView {...props} />
      </DataProvider>,
    );
  });
}

const pick = (id: string) =>
  act(async () => {
    container.querySelector<HTMLInputElement>('[aria-label="Search task"]')!.focus();
    container.querySelector<HTMLButtonElement>(`[data-pick="${id}"]`)!.click();
  });
/** Types into the box that has the focus and leaves it, as Enter does. */
const enter = (text: string) =>
  act(async () => {
    const box = document.activeElement as HTMLInputElement;
    const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    set.call(box, text);
    box.dispatchEvent(new Event("input", { bubbles: true }));
    box.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
  });
const focused = () => document.activeElement!.getAttribute("aria-label");

const setUpGrid = async () => {
  provideCatalogue("en", {});
  await setLanguage("en");
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(new Date("2026-11-11T12:00:00Z")); // a Wednesday
  sessionStorage.setItem("obop-user", "ada");
  vi.mocked(call)
    .mockReset()
    .mockResolvedValue({ kind: "ok" } as never);
  notify.mockReset();
  container = document.body.appendChild(document.createElement("div"));
  root = createRoot(container);
};
const tearDownGrid = async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.useRealTimers();
};

describe("a line added to the week", () => {
  beforeEach(setUpGrid);
  afterEach(tearDownGrid);

  it("has the cursor on today, so what is typed next is an entry of today", async () => {
    await mount();
    await pick("t1");
    expect(focused()).toContain("Wednesday, November 11");
    await enter("1:30");
    expect(vi.mocked(call).mock.calls[0]!.slice(1, 3)).toEqual([
      "timesheets_entry.create",
      { task_id: "t1", worked_on: "2026-11-11", minutes: 90 },
    ]);
  });

  it("on a phone goes to the chosen day", async () => {
    vi.stubGlobal("matchMedia", (q: string) => ({
      matches: q.includes("max-width"),
      addEventListener() {},
      removeEventListener() {},
    }));
    await mount();
    const days = container.querySelectorAll<HTMLButtonElement>('[role="tab"]');
    await act(async () => days[4]!.click());
    await pick("t1");
    expect(focused()).toContain("Friday, November 13");
    vi.unstubAllGlobals();
  });

  it("goes to the line that is there already", async () => {
    await mount([
      {
        id: "e1",
        task_id: "t2",
        worked_on: "2026-11-09",
        minutes: 60,
        state: "draft",
        worker: "ada",
      },
    ]);
    await pick("t2");
    expect(focused()).toContain("Wednesday, November 11");
    expect(container.querySelectorAll("tbody tr")).toHaveLength(1);
  });

  it("goes to the first day that can be typed into when today is locked", async () => {
    await mount([
      {
        id: "e1",
        task_id: "t2",
        worked_on: "2026-11-11",
        minutes: 60,
        state: "approved",
        worker: "ada",
      },
    ]);
    await pick("t2");
    expect(focused()).toContain("Monday, November 9");
  });
});

describe("a cell whose text was not taken", () => {
  beforeEach(setUpGrid);
  afterEach(tearDownGrid);
  const line: Row = {
    id: "e1",
    task_id: "t2",
    worked_on: "2026-11-09",
    minutes: 60,
    state: "draft",
    worker: "ada",
  };
  const cell = (day: string) =>
    container.querySelector<HTMLInputElement>(`input[data-day="2026-11-${day}"]`)!;
  const typeInto = async (day: string, text: string) => {
    await act(async () => cell(day).focus());
    await enter(text);
  };
  const escape = () =>
    act(async () => {
      document.activeElement!.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
      );
    });
  const why = (day: string) =>
    document.getElementById(cell(day).getAttribute("aria-describedby") ?? "")?.textContent;

  it("keeps the text, is marked, says why beside itself and sends no note", async () => {
    await mount([line]);
    await typeInto("10", "abc");
    expect(cell("10").value).toBe("abc");
    expect(cell("10").getAttribute("aria-invalid")).toBe("true");
    expect(why("10")).toBe("Type hours as 8, 1.5 or 1:30, at most 24.");
    expect(notify).not.toHaveBeenCalled();
    // Coming back finds what was typed; the right text takes the mark away.
    await act(async () => cell("10").focus());
    expect(cell("10").value).toBe("abc");
    await enter("2");
    expect(cell("10").getAttribute("aria-invalid")).toBeNull();
    expect(why("10")).toBeUndefined();
  });

  it("Escape brings the stored value back", async () => {
    await mount([line]);
    await typeInto("09", "abc");
    await act(async () => cell("09").focus());
    await escape();
    expect(cell("09").value).toBe("1 h");
    expect(cell("09").getAttribute("aria-invalid")).toBeNull();
    expect(vi.mocked(call)).not.toHaveBeenCalled();
  });

  it("keeps the text the server refused, with the server's words", async () => {
    vi.mocked(call).mockResolvedValue({ kind: "error", message: "The week is closed" } as never);
    await mount([line]);
    await typeInto("10", "3");
    expect(cell("10").value).toBe("3");
    expect(why("10")).toBe("The week is closed");
    expect(notify).not.toHaveBeenCalled();
  });

  it("holds Submit week back and takes the cursor there", async () => {
    await mount([line]);
    await typeInto("12", "abc");
    const submit = [...container.querySelectorAll("button")].find((b) =>
      b.textContent!.includes("week ("),
    )!;
    await act(async () => submit.click());
    expect(vi.mocked(call)).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(cell("12"));
    // Once it is put right, the week goes.
    await enter("");
    await act(async () => submit.click());
    expect(vi.mocked(call).mock.calls.map((c) => c[1])).toEqual(["timesheets_entry.submit"]);
  });
});

describe("the week of everyone", () => {
  beforeEach(setUpGrid);
  afterEach(tearDownGrid);
  const time = (id: string, worker: string, day: string, minutes: number): Row => ({
    id,
    task_id: "t2",
    worked_on: `2026-11-${day}`,
    minutes,
    state: "draft",
    worker,
  });
  const employee: ModelMeta = {
    name: "hr_employee",
    description: "",
    can_create: false,
    can_update: false,
    can_delete: false,
    fields: [field("name", { required: true }), field("user"), field("state")],
    actions: [],
  };
  const people = [
    { id: "h1", name: "Zoe Berg", user: "ada", state: "active" },
    { id: "h2", name: "Bo Lund", user: "bo", state: "active" },
    { id: "h3", name: "Cy Idle", user: "cy", state: "active" },
    { id: "h4", name: "Di Gone", user: "di", state: "offboarded" },
    { id: "h5", name: "No Login", user: "", state: "active" },
  ];
  const heads = () =>
    [...container.querySelectorAll("tbody tr.tsgrid-person th")].map((e) => e.textContent);
  const lines = () => container.querySelectorAll("tbody tr:not(.tsgrid-person)").length;
  const everyone = async () => {
    const radio = [...container.querySelectorAll<HTMLButtonElement>('[role="radio"]')].find(
      (b) => b.textContent === "Everyone",
    )!;
    await act(async () => radio.click());
  };

  it("groups by person with their sums, folds, and names who has no time yet", async () => {
    vi.mocked(search).mockResolvedValue({
      rows: [time("a", "ada", "09", 60), time("b", "bo", "10", 90)],
      total: 2,
      denied: [],
    });
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => Response.json({ value: { rows: people, total: people.length } })),
    );
    await mount([], { ...entry, access: { own: "worker" } }, [employee], {
      filter: [],
      order: [],
    });
    await everyone();
    await act(async () => {});
    expect(heads()).toEqual(["Bo Lund", "Zoe Berg", "Cy Idle"]);
    const sums = [...container.querySelectorAll("tbody tr.tsgrid-person")][0]!;
    expect([...sums.querySelectorAll("td")].map((td) => td.textContent)).toEqual([
      "",
      "1 h 30",
      "",
      "",
      "",
      "",
      "",
      "1 h 30",
    ]);
    expect(container.textContent).toContain("No time yet");
    expect(lines()).toBe(2);
    const fold = container.querySelector<HTMLButtonElement>(".tsgrid-fold")!;
    expect(fold.getAttribute("aria-expanded")).toBe("true");
    await act(async () => fold.click());
    expect(fold.getAttribute("aria-expanded")).toBe("false");
    expect(lines()).toBe(1);
    vi.unstubAllGlobals();
  });

  it("names a person once when they add a line before they have any time", async () => {
    sessionStorage.setItem("obop-user", "cy");
    vi.mocked(search).mockResolvedValue({
      rows: [time("a", "ada", "09", 60)],
      total: 1,
      denied: [],
    });
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => Response.json({ value: { rows: people, total: people.length } })),
    );
    await mount([], { ...entry, access: { own: "worker" } }, [employee], {
      filter: [],
      order: [],
    });
    await everyone();
    await act(async () => {});
    expect(heads()).toEqual(["Zoe Berg", "Bo Lund", "Cy Idle"]);
    await pick("t1");
    expect(heads().filter((h) => h === "Cy Idle")).toHaveLength(1);
    expect(heads()).toEqual(["Cy Idle", "Zoe Berg", "Bo Lund"]);
    vi.unstubAllGlobals();
  });
});

describe("a search whose entries are outside the week", () => {
  beforeEach(setUpGrid);
  afterEach(tearDownGrid);

  it("says so and offers everyone's and the list", async () => {
    vi.mocked(search).mockReset().mockResolvedValue({ rows: [], total: 0, denied: [] });
    location.hash = "#/timesheets/timesheets_entry";
    const manager: ModelMeta = { ...entry, access: { own: "worker", sees_all: true } };
    const filter = [{ field: "state", op: "eq" as const, value: "draft" }];
    await mount([], manager, [], { filter, order: [] }, 15);
    const none = () => container.querySelector(".tsgrid-none")!;
    expect(none().textContent).toContain(
      "15 entries match the search, none of yours in this week.",
    );
    const button = (label: string) =>
      [...none().querySelectorAll("button")].find((b) => b.textContent === label)!;
    await act(async () => button("Show in the list").click());
    expect(location.hash).toContain("view=list");
    await act(async () => button("Everyone").click());
    expect(none().textContent).toContain("15 entries match the search, none in this week.");
  });
});
