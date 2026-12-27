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
  actions: [],
  access: { own: "worker", sees_all: false },
};

let container: HTMLDivElement;
let root: Root;

async function mount(rows: Row[] = []) {
  const props = {
    model: entry,
    title: "Time",
    fields: entry.fields,
    rows,
    state: emptyState(),
    setState: () => {},
    onOpen: () => {},
    canCreate: true,
    canUpdate: true,
  } as unknown as ViewProps;
  await act(async () => {
    root.render(
      <DataProvider
        token="t"
        modules={[{ id: "timesheets", name: "Timesheets", models: [entry] }]}
        apps={[]}
        notify={() => {}}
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

describe("a line added to the week", () => {
  beforeEach(async () => {
    provideCatalogue("en", {});
    await setLanguage("en");
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(new Date("2026-11-11T12:00:00Z")); // a Wednesday
    sessionStorage.setItem("obop-user", "ada");
    vi.mocked(call)
      .mockReset()
      .mockResolvedValue({ kind: "ok" } as never);
    container = document.body.appendChild(document.createElement("div"));
    root = createRoot(container);
  });
  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
    vi.useRealTimers();
  });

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
