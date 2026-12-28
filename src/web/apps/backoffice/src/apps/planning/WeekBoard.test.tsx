// @vitest-environment jsdom
// "Week published" is only said of a week that is loaded with every shift published: each publish
// reloads the week, and an unloaded week has no unpublished shift either.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, expect, it, vi } from "vite-plus/test";

const answers: ((r: unknown) => void)[] = [];
vi.mock("../../api.ts", async (original) => ({
  ...(await original<object>()),
  search: () => new Promise((done) => answers.push(done)),
}));
const data = { token: "t", mutations: 0, models: new Map(), lang: "en", refText: () => "" };
vi.mock("../../data.tsx", async (original) => ({
  ...(await original<object>()),
  useData: () => data,
}));
const { WeekBoard } = await import("./WeekBoard.tsx");

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
const props = {
  app: { id: "planning" },
  route: { week: "2026-12-21" },
  go: () => {},
  model: {
    fields: [{ name: "state", options: [] }],
    actions: [{ id: "planning_shift.publish" }],
    can_create: false,
  },
} as never;
const shift = (state: string) => ({ id: "s1", name: "Morning", work_date: "2026-12-22", state });

beforeEach(() => {
  answers.length = 0;
});

it("says a week is published only once it is loaded", async () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  const show = () =>
    act(async () => root.render(createElement(WeekBoard, { ...(props as object) } as never)));
  const button = () =>
    [...host.querySelectorAll("button")].find((b) => /publish/i.test(b.textContent ?? ""))!;
  const answer = (state: string) => act(async () => answers.pop()!({ rows: [shift(state)] }));

  await show();
  expect(button().textContent).toBe("Publish week");
  expect(button().disabled).toBe(true);
  await answer("open");
  expect(button().textContent).toBe("Publish week (1)");
  data.mutations++;
  await show();
  expect(button().textContent).toBe("Publish week");
  await answer("published");
  expect(button().textContent).toBe("Week published");
  await act(async () => root.unmount());
});

it("offers a new shift and says how on a week without shifts (U166)", async () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  const go = vi.fn();
  const planner = {
    ...(props as { model: object }),
    go,
    model: {
      name: "planning_shift",
      description: "",
      fields: [{ name: "state", options: [] }],
      actions: [{ id: "planning_shift.publish" }],
      can_create: true,
    },
  };
  await act(async () => root.render(createElement(WeekBoard, planner as never)));
  await act(async () => answers.pop()!({ rows: [] }));
  const button = (name: string) =>
    [...host.querySelectorAll("button")].find((b) => b.textContent?.trim() === name)!;

  expect(button("Publish week").disabled).toBe(true);
  expect(host.textContent).not.toContain("Week published");
  expect(host.textContent).toContain(
    "No shifts this week yet. Click a cell to add one for that person and day.",
  );
  expect(button("New shift").className).toContain("primary");
  expect(button("Publish week").className).not.toContain("primary");
  await act(async () => button("New shift").click());
  expect(go).toHaveBeenLastCalledWith({
    app: "planning",
    model: "planning_shift",
    id: "new",
    full: "1",
  });
  await act(async () => root.unmount());
});
