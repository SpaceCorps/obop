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
    ["projects_task", { model: { name: "projects_task", actions: [], fields: [] } }],
  ]),
  linkTo: () => null,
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
