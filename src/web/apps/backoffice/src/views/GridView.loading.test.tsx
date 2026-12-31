// @vitest-environment jsdom
// Hours that could not be loaded are not taken for no hours: the timesheet says so and offers to try
// again, and until it is known what is there nothing can be typed, added or submitted. What was
// saved or typed stays, and is not written twice.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { FieldMeta, ModelMeta, Row } from "../api.ts";
import type { App } from "../Chrome.tsx";
import { DataProvider } from "../data.tsx";
import { ModelPage } from "../ModelPage.tsx";
import { backoff } from "../net.ts";
import { emptyState } from "../query.ts";
import { useRoute } from "../route.ts";
import { GridView } from "./GridView.tsx";
import type { ViewProps } from "./types.ts";

vi.mock("../inputs/RefPicker.tsx", () => ({
  RefPicker: (p: { onChange: (v: unknown) => void; readOnly?: boolean }) => (
    <button type="button" data-pick disabled={p.readOnly} onClick={() => p.onChange("t3")} />
  ),
}));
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
const entry: ModelMeta = {
  name: "timesheets_entry",
  description: "",
  can_create: true,
  can_update: true,
  can_delete: true,
  fields: [
    field("task_id", { kind: "ref", to: "projects_task", required: true }),
    field("worked_on", { kind: "date", required: true }),
    field("minutes", { kind: "number", required: true }),
    field("state", { kind: "select", options: ["draft", "submitted"] }),
    field("worker"),
  ],
  actions: [
    {
      id: "timesheets_entry.submit",
      description: "",
      needs_approval: false,
      field: "state",
      from: "draft",
      to: "submitted",
    },
  ],
  access: { own: "worker", sees_all: true },
  ui: { default_view: "grid" },
} as ModelMeta;
const module = { id: "timesheets", name: "Timesheets", models: [entry] };
const app = { ...module, color: "#000", module } as unknown as App;

const WHY = "The database cannot be reached";
const time = (id: string, task_id: string, day: string, minutes: number, worker = "ada"): Row => ({
  id,
  task_id,
  worked_on: `2026-${day}`,
  minutes,
  state: "draft",
  worker,
});

/** The made-up server: what it holds, what it was sent, and how it answers a read of the period. */
let db: Row[];
let sent: string[];
let reads: "right" | "fail" | "fail everything" | "wait";
let waiting: (() => void)[];
let refuse = "";
const answer = (value: unknown) => Response.json({ value, denied: [] });
async function server(url: string, init: RequestInit): Promise<Response> {
  const [model, verb] = /\/api\/(\w+)\/(\w+)/.exec(url)!.slice(1);
  const body = JSON.parse(String(init.body)) as Row & {
    filter?: any[];
    limit?: number;
    worked_on: string;
    minutes: number;
  };
  if (model !== entry.name) return answer({ rows: [], total: 0 });
  if (verb === "search") {
    const period = body.limit !== 1;
    if (reads === "fail everything" || (reads === "fail" && period))
      return Response.json({ error: WHY }, { status: 500 });
    // What is there when the question comes, however late the answer is.
    const rows = db.filter((r) =>
      (body.filter ?? []).every((f) => {
        const v = String(r[f.field]);
        return f.op === "gte" ? v >= f.value : f.op === "lte" ? v <= f.value : v === f.value;
      }),
    );
    if (reads === "wait" && period) await new Promise<void>((go) => waiting.push(go));
    return answer({ rows, total: rows.length });
  }
  const { id, ...rest } = body;
  sent.push(`${verb} ${verb === "create" ? `${body.worked_on} ${body.minutes}` : id}`);
  if (refuse) return Response.json({ error: refuse }, { status: 400 });
  if (verb === "create") {
    const row = { ...time(`new${sent.length}`, "", "", 0), ...rest };
    db = [...db, row];
    return answer(row);
  }
  if (verb === "delete") db = db.filter((r) => r.id !== id);
  else
    db = db.map((r) =>
      r.id === id ? { ...r, ...(verb === "submit" ? { state: "submitted" } : rest) } : r,
    );
  return answer(db.find((r) => r.id === id) ?? { id });
}

let container: HTMLDivElement;
let root: Root;
const notify = vi.fn();
let page = 0;

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en");
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(new Date("2026-11-11T12:00:00Z")); // a Wednesday
  sessionStorage.setItem("obop-user", "ada");
  backoff.delays = [];
  db = [time("a", "t1", "11-09", 480), time("b", "t2", "11-10", 30), time("c", "t1", "11-10", 60)];
  sent = [];
  reads = "right";
  waiting = [];
  refuse = "";
  notify.mockReset();
  vi.stubGlobal("fetch", vi.fn(server));
  container = document.body.appendChild(document.createElement("div"));
  root = createRoot(container);
});
afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

const phone = () =>
  vi.stubGlobal("matchMedia", (q: string) => ({
    matches: q.includes("max-width"),
    addEventListener() {},
    removeEventListener() {},
  }));

const settle = () => act(async () => void (await new Promise((r) => setTimeout(r, 0))));
function Page() {
  const [route, go] = useRoute();
  return <ModelPage app={app} model={entry} route={route} go={go} />;
}
async function mount(query = "?week=2026-11-09", view = <Page />) {
  location.hash = `#/timesheets/${entry.name}${query}`;
  await act(async () =>
    root.render(
      <DataProvider
        key={++page}
        token="t"
        modules={[module]}
        apps={[]}
        notify={notify}
        confirm={async () => true}
        linkFor={() => null}
      >
        {view}
      </DataProvider>,
    ),
  );
  await settle();
}
const answerAll = async () => {
  reads = "right";
  for (const go of waiting.splice(0)) go();
  await settle();
};

const button = (label: string) =>
  [...container.querySelectorAll("button")].find(
    (b) => (b.getAttribute("aria-label") ?? b.textContent) === label,
  )!;
const press = async (label: string) => {
  const b = button(label);
  await act(async () => {
    b.focus();
    b.click();
  });
  await settle();
};
const box = (day: string, line = "t1|ada") =>
  container.querySelector<HTMLInputElement>(`input[data-day="2026-${day}"][data-line="${line}"]`)!;
const enter = async (day: string) => {
  // A phone shows the boxes of one day.
  const tab = container.querySelectorAll<HTMLButtonElement>('[role="tab"]');
  if (tab.length)
    await act(async () => tab[Number(day.slice(3)) - (tab.length === 7 ? 9 : 1)]!.click());
  await act(async () => box(day).focus());
};
/** Types into the box that has the focus, as far as it lets itself be typed in. */
const type = (text: string) =>
  act(async () => {
    const at = document.activeElement as HTMLInputElement;
    if (at.readOnly) return;
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(at, text);
    at.dispatchEvent(new Event("input", { bubbles: true }));
  });
const leave = async () => {
  await act(async () => (document.activeElement as HTMLElement).blur());
  await settle();
};
const alerts = () => [...container.querySelectorAll('[role="alert"]')].map((e) => e.textContent);
const says = (text: string) => container.textContent!.includes(text);
const total = () =>
  container.querySelector("tfoot .tsgrid-total, .tsgrid-foot strong")?.textContent;
const submit = () =>
  [...container.querySelectorAll("button")].find((b) => /ubmit/.test(b.textContent!));
const bar = () => container.querySelectorAll(".calnav button").length;

for (const [device, asPhone] of [
  ["a computer", false],
  ["a phone", true],
] as const)
  for (const [period, query, next, before] of [
    ["week", "?week=2026-11-09", "Next week", "Previous week"],
    ["month", "?month=2026-11", "Next month", "Previous month"],
  ] as const)
    describe(`a ${period} on ${device}`, () => {
      beforeEach(() => {
        if (asPhone) phone();
      });

      it("that can't be loaded says why where the lines were, and tries again", async () => {
        await mount(query);
        reads = "fail";
        await press(next);
        expect(alerts()).toEqual([`Could not load records${WHY}Try again`]);
        expect(notify).not.toHaveBeenCalled();
        expect(bar()).toBe(3);
        expect(document.activeElement).toBe(button(next));
        expect(container.querySelector(".tsgrid-table, .tsgrid-days, [data-pick]")).toBeNull();
        expect(says("Loading…") || says("Nothing to submit") || says("0 min")).toBe(false);

        // The message is about that period only.
        reads = "wait";
        await press(before);
        expect(alerts()).toEqual([]);
        await press(next);
        expect(alerts()).toEqual([]);
        reads = "fail";
        for (const go of waiting.splice(0)) go();
        await press(before);
        reads = "right";
        await press("Try again");
        expect(alerts()).toEqual([]);
        expect(document.activeElement).toBe(container.querySelector(".calhead"));
        expect(total()).toBe("9 h 30");
      });

      it("counts and offers nothing while it loads, not even an added line", async () => {
        await mount(query);
        await act(async () => container.querySelector<HTMLButtonElement>("[data-pick]")!.click());
        expect(container.querySelector('[data-line="t3|ada"]')).not.toBeNull();
        reads = "wait";
        await press(next);
        expect(says("Loading…")).toBe(true);
        expect(container.querySelector("[data-line]")).toBeNull();
        expect(container.querySelector<HTMLButtonElement>("[data-pick]")!.disabled).toBe(true);
        expect(says("Nothing to submit") || says("0 min")).toBe(false);
        expect(submit()!.disabled).toBe(true);
        await answerAll();
        expect(container.querySelector('[data-line="t3|ada"]')).not.toBeNull();
        expect(submit()!.textContent).toBe("Nothing to submit");
      });

      it("keeps hours whose second read fails, and does not write them twice", async () => {
        await mount(query);
        await enter("11-12");
        await type("8");
        reads = "fail";
        await leave();
        // Typed again; on a phone the box is made anew when another day was looked at.
        await enter("11-13");
        await enter("11-12");
        await type("8");
        await leave();
        expect(sent).toEqual(["create 2026-11-12 480"]);
        expect(box("11-12").value).toBe("8 h");
        expect(box("11-12").readOnly).toBe(true);
        expect(alerts()).toHaveLength(1);
        expect(notify).not.toHaveBeenCalled();
        expect(total()).toBe("…");
        expect(says("Nothing to submit")).toBe(false);
        expect(submit()!.disabled).toBe(true);

        reads = "right";
        await press("Try again");
        expect(alerts()).toEqual([]);
        expect(total()).toBe("17 h 30");
        await enter("11-13");
        await type("1");
        await leave();
        expect(sent).toEqual(["create 2026-11-12 480", "create 2026-11-13 60"]);
      });
    });

describe("a read of the same week that fails", () => {
  it("keeps what is typed in another cell, with the focus, and saves it once", async () => {
    await mount();
    await enter("11-12");
    await type("8");
    reads = "wait";
    await leave();
    await enter("11-13");
    await type("3");
    const at = box("11-13");
    reads = "fail everything";
    // Another write asks again, and the page's own question fails as well.
    await act(async () => void dispatchEvent(new Event("focus")));
    vi.setSystemTime(new Date("2026-11-11T12:01:00Z"));
    await act(async () => void dispatchEvent(new Event("focus")));
    await settle();
    expect(alerts()).toHaveLength(1);
    expect(document.activeElement).toBe(at);
    expect(at.readOnly).toBe(false);
    await type("3.5");
    await leave();
    expect(at.value).toBe("3.5");
    expect(at.getAttribute("aria-invalid")).toBe("true");
    expect(sent).toHaveLength(1);
    await press("Try again");
    expect(alerts()).toHaveLength(1);
    expect(at.value).toBe("3.5");
    reads = "right";
    await press("Try again");
    expect(box("11-13").value).toBe("3.5");
    await enter("11-13");
    await leave();
    expect(sent).toEqual(["create 2026-11-12 480", "create 2026-11-13 210"]);
    expect(box("11-13").getAttribute("aria-invalid")).toBeNull();
  });

  it("shows changed hours as they were saved", async () => {
    await mount();
    await enter("11-09");
    await type("6");
    reads = "fail";
    await leave();
    await enter("11-09");
    expect(box("11-09").value).toBe("6:00");
    await leave();
    expect(box("11-09").value).toBe("6 h");
    expect(sent).toEqual(["update a"]);
  });

  it("shows cleared hours as cleared", async () => {
    await mount();
    await enter("11-09");
    await type("");
    reads = "fail";
    await leave();
    await enter("11-09");
    expect(box("11-09").value).toBe("");
    await leave();
    expect(box("11-09").value).toBe("");
    expect(sent).toEqual(["delete a"]);
  });

  it("does not offer what was submitted a second time", async () => {
    await mount();
    reads = "fail";
    await press("Submit week (3)");
    expect(sent).toEqual(["submit a", "submit c", "submit b"]);
    expect(submit()!.disabled).toBe(true);
  });

  it("leaves the server's reason at a cell it refused", async () => {
    await mount();
    refuse = "The week is closed";
    await enter("11-12");
    await type("8");
    await leave();
    refuse = "";
    await enter("11-13");
    await type("1");
    reads = "fail";
    await leave();
    await enter("11-12");
    await leave();
    expect(box("11-12").value).toBe("8");
    expect(box("11-12").parentElement!.textContent).toBe("The week is closed");
  });

  it("shows no sums of a person either", async () => {
    db.push(time("d", "t1", "11-09", 120, "bo"));
    await mount("?week=2026-11-09&tab=team");
    const sums = () =>
      [...container.querySelectorAll(".tsgrid-person td.num, .tsgrid-total.num")]
        .map((e) => e.textContent)
        .filter(Boolean);
    expect(sums()).toContain("2 h");
    await enter("11-12");
    await type("8");
    reads = "fail";
    await leave();
    expect(new Set(sums())).toEqual(new Set(["…"]));
    expect(box("11-09", "t1|bo").value).toBe("2 h");
  });
});

describe("a slow server", () => {
  it("lets five days be filled one after the other", async () => {
    await mount();
    reads = "wait";
    const days = ["11-11", "11-12", "11-13", "11-14", "11-15"];
    for (const day of days) {
      const at = box(day);
      await enter(day);
      expect(at.readOnly).toBe(false);
      await type("1");
      await settle();
      expect(document.activeElement).toBe(at);
      expect(box(day)).toBe(at);
    }
    await leave();
    await answerAll();
    expect(sent).toEqual(days.map((day) => `create 2026-${day} 60`));
    expect(days.map((day) => box(day).value)).toEqual(Array(5).fill("1 h"));
    expect(total()).toBe("14 h 30");
  });

  it("does not write hours twice in a cell entered again before the week is read", async () => {
    await mount();
    await enter("11-12");
    await type("8");
    reads = "wait";
    await leave();
    await enter("11-12");
    await type("8");
    await leave();
    await answerAll();
    expect(sent).toEqual(["create 2026-11-12 480"]);
  });

  it("does not delete an entry that came while its empty cell was only entered", async () => {
    await mount();
    await enter("11-12");
    db.push(time("x", "t1", "11-12", 240));
    vi.setSystemTime(new Date("2026-11-11T12:01:00Z"));
    await act(async () => void dispatchEvent(new Event("focus")));
    await settle();
    await leave();
    expect(box("11-12").value).toBe("4 h");
    expect(sent).toEqual([]);
  });

  it("keeps a saved cell when a read that began before is answered after it", async () => {
    await mount();
    reads = "wait";
    vi.setSystemTime(new Date("2026-11-11T12:01:00Z"));
    await act(async () => void dispatchEvent(new Event("focus")));
    await enter("11-12");
    await type("8");
    // The old answer comes after the save, before the page has asked again.
    const old = waiting.splice(0);
    const tick = () => new Promise((r) => setTimeout(r, 0));
    await act(async () => {
      (document.activeElement as HTMLElement).blur();
      await tick();
      for (const go of old) go();
      await tick();
    });
    expect(sent).toHaveLength(1);
    expect(box("11-12").value).toBe("8 h");
    await answerAll();
    expect(box("11-12").value).toBe("8 h");
  });
});

it("a search the browser answers can be typed in at once", async () => {
  const props = {
    model: entry,
    title: "Time",
    fields: entry.fields,
    rows: db,
    state: emptyState(),
    setState: () => {},
    onOpen: () => {},
    canCreate: true,
    canUpdate: true,
    total: 3,
  } as unknown as ViewProps;
  reads = "fail";
  await mount(undefined, <GridView {...props} />);
  expect(alerts()).toEqual([]);
  expect(total()).toBe("9 h 30");
  expect(submit()!.textContent).toBe("Submit week (3)");
  await enter("11-12");
  await type("8");
  await leave();
  expect(sent).toEqual(["create 2026-11-12 480"]);
});
