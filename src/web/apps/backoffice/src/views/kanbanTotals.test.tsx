// @vitest-environment jsdom
// The heads of a board's columns are as high as each other: where one column shows a total, the
// others keep an empty line in its place (U084).
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { Command, FieldMeta, ModelMeta, ModuleMeta, Row } from "../api.ts";
import { DataProvider } from "../data.tsx";
import { emptyState } from "../query.ts";
import { KanbanView } from "./KanbanView.tsx";
import type { ViewProps } from "./types.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const state: FieldMeta = {
  name: "state",
  kind: "select",
  description: "",
  class: "none",
  personal_data: false,
  required: true,
  options: ["requested", "approved"],
};
const approve: Command = {
  id: "leave.approve",
  description: "approve",
  needs_approval: false,
  field: "state",
  from: "requested",
  to: "approved",
  ui: { primary: true },
};
const model: ModelMeta = {
  name: "leave",
  description: "",
  can_create: true,
  can_update: true,
  can_delete: true,
  fields: [
    {
      name: "title",
      kind: "text",
      description: "",
      class: "none",
      personal_data: false,
      required: true,
    },
    state,
    {
      name: "amount",
      kind: "money",
      description: "",
      class: "none",
      personal_data: false,
      required: false,
    },
  ],
  actions: [approve],
};
const modules: ModuleMeta[] = [{ id: "hr", name: "HR", models: [model] }];
const rows: Row[] = [{ id: "r1", title: "Summer", state: "requested", amount: 1200 }];

let container: HTMLDivElement;
let root: Root;
let confirm: ReturnType<typeof vi.fn>;

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  localStorage.clear();
  confirm = vi.fn(async () => false);
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => new Response(JSON.stringify({ value: { rows: [], total: 0 } }))),
  );
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
  const props: ViewProps = {
    model,
    title: "Time off",
    fields: model.fields,
    rows,
    state: { ...emptyState(), group: ["state"] },
    setState: () => {},
    selectedId: "",
    onOpen: () => {},
    canCreate: true,
    canUpdate: true,
    update: async () => null,
    create: async () => null,
    moveState: async () => null,
    total: rows.length,
    fetchAll: async () => ({ rows: [], total: 0, complete: true }) as never,
    canDelete: true,
    setDialog: () => {},
    newWith: () => {},
    drill: () => {},
  };
  await act(async () => {
    root.render(
      <DataProvider
        token="t"
        modules={modules}
        apps={[]}
        notify={vi.fn() as never}
        confirm={confirm as never}
        linkFor={() => null}
      >
        <KanbanView {...props} />
      </DataProvider>,
    );
  });
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("the heads of a board", () => {
  it("keep a line for the total in a column without one", () => {
    const sums = [...container.querySelectorAll(".kcol header")].map((h) => {
      const sum = h.querySelector(".sum");
      return sum ? (sum.getAttribute("aria-hidden") ? "empty" : "total") : "none";
    });
    expect(sums).toEqual(["total", "empty"]);
  });
});
