// @vitest-environment jsdom
// The time spent on a task (U241): the button of the time entries says how much they add up to.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { ModuleMeta } from "./api.ts";
import { DataProvider } from "./data.tsx";
import { RelatedChips } from "./RelatedChips.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const field = (name: string, kind: string, more: object = {}) => ({
  name,
  kind,
  class: "none",
  description: "",
  ...more,
});
const projects = {
  id: "projects",
  name: "Projects",
  models: [{ name: "projects_task", description: "", fields: [], actions: [] }],
} as unknown as ModuleMeta;
const timesheets = {
  id: "timesheets",
  name: "Timesheets",
  models: [
    {
      name: "timesheets_entry",
      description: "",
      ui: { card_sum: "minutes" },
      fields: [
        field("task_id", "ref", { to: "projects_task" }),
        field("minutes", "number", { ui: { display: "duration_minutes" } }),
      ],
      actions: [],
    },
  ],
} as unknown as ModuleMeta;

it("shows the count of the time entries and the time they add up to", async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  vi.stubGlobal(
    "fetch",
    vi.fn(async () =>
      Response.json({
        value: {
          rows: [],
          total: 7,
          groups: [{ key: {}, count: 7, measures: { "sum:minutes": 780 } }],
        },
        denied: [],
      }),
    ),
  );
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () =>
    root.render(
      <DataProvider
        token="t"
        modules={[projects, timesheets]}
        apps={[]}
        notify={() => {}}
        confirm={async () => true}
        linkFor={() => "#/x"}
      >
        <RelatedChips model={projects.models[0]!} id="t1" />
      </DataProvider>,
    ),
  );
  await act(async () => new Promise((r) => setTimeout(r, 0)));
  expect(container.querySelector(".smart-n")?.textContent).toBe("7 · 13 h");
  await act(async () => root.unmount());
  vi.unstubAllGlobals();
});
