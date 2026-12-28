// @vitest-environment jsdom
// The progress of a project: the server counts every task, however many there are, and the page
// rounds as the server does, so it agrees with the project list.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";
import { aggregate, search } from "../../api.ts";
import { ProjectPanel } from "./ProjectPanel.tsx";

const data = vi.hoisted(() => ({
  token: "t",
  mutations: 0,
  models: new Map([
    ["projects_task", { model: { name: "projects_task", actions: [] as object[], fields: [] } }],
  ]),
  linkTo: () => null,
  run: vi.fn(),
  notify: vi.fn(),
}));
vi.mock("../../data.tsx", () => ({ useData: () => data }));
vi.mock("../../api.ts", async (original) => ({
  ...(await original<typeof import("../../api.ts")>()),
  search: vi.fn(),
  aggregate: vi.fn(),
}));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

/** The panel of a project whose tasks are in these states. */
async function shown(states: Record<string, number>) {
  const groups = Object.entries(states).map(([state, count]) => ({ key: { state }, count }));
  const total = groups.reduce((n, g) => n + g.count, 0);
  vi.mocked(aggregate).mockResolvedValue({ groups, total } as never);
  vi.mocked(search).mockResolvedValue({ rows: [], total: 0 } as never);
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () => {
    const props = { row: { id: "p1" }, busy: false } as unknown as Parameters<
      typeof ProjectPanel
    >[0];
    root.render(<ProjectPanel {...props} />);
    await new Promise((done) => setTimeout(done, 0));
  });
  const text = container.textContent ?? "";
  act(() => root.unmount());
  return text;
}

describe("the progress of a project", () => {
  it("rounds as the server does", async () => {
    const text = await shown({ done: 1, todo: 7, cancelled: 2 });
    expect(text).toContain("13%");
    expect(text).toContain("1 of 8 tasks done");
  });

  it("counts every task, not only the first page", async () => {
    const text = await shown({ done: 500, todo: 100 });
    expect(text).toContain("83%");
    expect(text).toContain("500 of 600 tasks done");
    expect(text).not.toContain("Every task is done.");
  });
});

/** A project panel that stays up: `again` draws it once more, as a write elsewhere would. */
async function mounted(rows: () => unknown[]) {
  vi.mocked(aggregate).mockResolvedValue({ groups: [], total: 0 } as never);
  vi.mocked(search).mockImplementation((async () => ({ rows: rows(), total: 0 })) as never);
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  const props = { row: { id: "p1", state: "active" }, busy: false } as unknown as Parameters<
    typeof ProjectPanel
  >[0];
  const draw = async () =>
    act(async () => {
      root.render(<ProjectPanel {...props} />);
      await new Promise((done) => setTimeout(done, 0));
    });
  await draw();
  return {
    container,
    again: async () => {
      data.mutations++;
      await draw();
    },
    close: () => {
      act(() => root.unmount());
      container.remove();
    },
  };
}

const settle = () => act(async () => new Promise((done) => setTimeout(done, 0)));

describe("adding a task from the project", () => {
  const TASK_MODEL = { name: "projects_task", can_create: true, actions: [], fields: [] };

  /** `d.run` answered by hand, in order. */
  function answers() {
    const calls: { title: string; answer: (r: unknown) => void }[] = [];
    data.run.mockImplementation(
      (_: string, body: { title: string }) =>
        new Promise((answer) => calls.push({ title: body.title, answer })),
    );
    return calls;
  }

  async function type(input: HTMLInputElement, text: string) {
    const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    await act(async () => {
      set.call(input, text);
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
  }
  const enter = async (input: HTMLInputElement) => act(async () => input.form!.requestSubmit());

  it("keeps the box and takes the next titles while the first is still being saved", async () => {
    data.models.set("projects_task", { model: TASK_MODEL });
    const calls = answers();
    const p = await mounted(() => []);
    const input = p.container.querySelector<HTMLInputElement>(".prj-add input")!;
    input.focus();
    for (const title of ["a", "b", "c"]) {
      await type(input, title);
      await enter(input);
      expect(input.value).toBe("");
      expect(input.disabled).toBe(false);
      expect(document.activeElement).toBe(input);
    }
    for (let i = 0; i < 3; i++) {
      await act(async () => calls[i]!.answer({ kind: "ok" }));
      await settle();
    }
    expect(calls.map((c) => c.title)).toEqual(["a", "b", "c"]);
    p.close();
  });

  it("brings the cursor back to the box when the Add button was used", async () => {
    data.models.set("projects_task", { model: TASK_MODEL });
    const calls = answers();
    const p = await mounted(() => []);
    const input = p.container.querySelector<HTMLInputElement>(".prj-add input")!;
    await type(input, "a");
    const add = p.container.querySelector<HTMLButtonElement>(".prj-add button")!;
    add.focus();
    await act(async () => add.click());
    await settle();
    expect(calls.map((c) => c.title)).toEqual(["a"]);
    expect(document.activeElement).toBe(input);
    p.close();
  });

  it("puts a refused title back, unless something else was typed meanwhile", async () => {
    data.models.set("projects_task", { model: TASK_MODEL });
    const calls = answers();
    const p = await mounted(() => []);
    const input = p.container.querySelector<HTMLInputElement>(".prj-add input")!;
    await type(input, "first");
    await enter(input);
    await act(async () => calls[0]!.answer({ kind: "error", message: "no" }));
    await settle();
    expect(input.value).toBe("first");
    await enter(input);
    await type(input, "next");
    await act(async () => calls[1]!.answer({ kind: "error", message: "no" }));
    await settle();
    expect(input.value).toBe("next");
    p.close();
  });

  it("moves the focus to the next tick box when the ticked task leaves the list", async () => {
    data.models.set("projects_task", {
      model: {
        ...TASK_MODEL,
        actions: [{ id: "projects_task.complete_now", field: "state", from: "todo", to: "done" }],
      },
    });
    data.run.mockResolvedValue({ kind: "ok" });
    let rows = [
      { id: "t1", title: "One", state: "todo" },
      { id: "t2", title: "Two", state: "todo" },
    ];
    const p = await mounted(() => rows);
    const box = (name: string) =>
      p.container.querySelector<HTMLInputElement>(`input[aria-label="Mark ${name} as done"]`)!;
    const tick = async (name: string) => {
      box(name).focus();
      await act(async () => box(name).click());
      await settle();
    };
    await tick("One");
    expect(box("One").disabled).toBe(false);
    rows = rows.slice(1);
    await p.again();
    expect(document.activeElement).toBe(box("Two"));
    await tick("Two");
    rows = [];
    await p.again();
    expect(document.activeElement).toBe(p.container.querySelector(".prj-add input"));
    p.close();
  });
});

describe("the time spent on a project (U241)", () => {
  /** A panel of a project with two tasks and these minutes logged on them. */
  async function withTime(minutes: number, access?: { sees_all: boolean }) {
    data.models.set("timesheets_entry", {
      model: { name: "timesheets_entry", actions: [], fields: [], access },
    } as never);
    vi.mocked(search).mockResolvedValue({ rows: [{ id: "t1" }, { id: "t2" }], total: 2 } as never);
    vi.mocked(aggregate).mockImplementation((async (_: string, model: string) =>
      model === "timesheets_entry"
        ? { total: 2, groups: [{ key: {}, count: 2, measures: { "sum:minutes": minutes } }] }
        : { total: 0, groups: [] }) as never);
    const container = document.createElement("div");
    const root = createRoot(container);
    const props = {
      row: { id: "p1", estimate_minutes: 2730 },
      busy: false,
    } as unknown as Parameters<typeof ProjectPanel>[0];
    await act(async () => root.render(<ProjectPanel {...props} />));
    await act(async () => new Promise((done) => setTimeout(done, 0)));
    const fact = [...container.querySelectorAll(".prj-facts > div")].find((d) =>
      /Spent|Your time/.test(d.textContent ?? ""),
    );
    const out = { text: fact?.textContent, over: fact?.classList.contains("over") };
    act(() => root.unmount());
    data.models.delete("timesheets_entry");
    return out;
  }

  it("sums the time of the project's tasks, and marks more than estimated", async () => {
    expect(await withTime(5550)).toEqual({ text: "Spent92 h 30", over: true });
    const asked = vi.mocked(aggregate).mock.calls.find((c) => c[1] === "timesheets_entry")!;
    expect(asked[2]).toEqual({
      filter: [{ field: "task_id", op: "in", value: ["t1", "t2"] }],
      measures: [{ op: "sum", field: "minutes" }],
    });
    expect(await withTime(60)).toEqual({ text: "Spent1 h", over: false });
  });

  it("calls it your time for someone who sees only their own entries", async () => {
    expect((await withTime(60, { sees_all: false })).text).toBe("Your time1 h");
  });
});
