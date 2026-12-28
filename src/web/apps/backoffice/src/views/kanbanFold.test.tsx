// @vitest-environment jsdom
// A finished column with many cards folds by itself only where the columns do not all fit (U121).
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";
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
  options: ["requested", "approved", "done"],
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
  ],
  actions: [approve],
};
const modules: ModuleMeta[] = [{ id: "hr", name: "HR", models: [model] }];
const rows: Row[] = Array.from({ length: 12 }, (_, i) => ({
  id: `r${i}`,
  title: "Away",
  state: "done",
}));
/** The board's room, as a ResizeObserver reports it. */
let room = 0;
class Observer {
  constructor(private tell: (entries: { contentRect: { width: number } }[]) => void) {}
  observe() {
    this.tell([{ contentRect: { width: room } }]);
  }
  disconnect() {}
}

let container: HTMLDivElement;
let root: Root;
let confirm: ReturnType<typeof vi.fn>;

async function mount(width: number) {
  room = width;
  vi.stubGlobal("ResizeObserver", Observer);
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
}

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("a finished column with many cards", () => {
  const folded = () => container.querySelectorAll(".kcol.folded").length;

  it("folds by itself where the columns do not all fit", async () => {
    await mount(600);
    expect(folded()).toBe(1);
  });

  it("stays open on a wide screen", async () => {
    await mount(1618);
    expect(folded()).toBe(0);
  });
});
