// @vitest-environment jsdom
// The cards of a board on the server come in the order the list and the gallery start in, newest
// first, until the person sorts them (U205).
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { FieldMeta, ModelMeta, ModuleMeta } from "../api.ts";
import { DataProvider } from "../data.tsx";
import { emptyState } from "../query.ts";
import { KanbanView } from "./KanbanView.tsx";
import type { ViewProps } from "./types.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const f = (name: string, kind: FieldMeta["kind"], more: Partial<FieldMeta> = {}): FieldMeta => ({
  name,
  kind,
  description: "",
  class: "none",
  personal_data: false,
  required: false,
  ...more,
});
const model: ModelMeta = {
  name: "order",
  description: "",
  can_create: true,
  can_update: true,
  can_delete: true,
  fields: [
    f("number", "text", { sequence: true }),
    f("state", "select", { options: ["draft", "confirmed"] }),
    f("ordered_on", "date", { required: true }),
  ],
  actions: [],
};
const modules: ModuleMeta[] = [{ id: "sales", name: "Sales", models: [model] }];

let container: HTMLDivElement;
let root: Root;
/** The bodies of the searches that fetch cards (an aggregate is a search too). */
let asked: { order?: unknown }[];

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  localStorage.clear();
  asked = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (_url: unknown, init?: RequestInit) => {
      const body = typeof init?.body === "string" ? JSON.parse(init.body) : {};
      const groups = [{ key: { state: "draft" }, count: 1, measures: {} }];
      if (body.aggregate) return new Response(JSON.stringify({ value: { groups, total: 1 } }));
      if (body.filter) asked.push(body);
      return new Response(JSON.stringify({ value: { rows: [], total: 0 } }));
    }),
  );
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
});

async function draw(order: { field: string; dir: "asc" | "desc" }[]) {
  const props: ViewProps = {
    model,
    title: "Orders",
    fields: model.fields,
    rows: [],
    server: { filter: [], order },
    state: { ...emptyState(), group: ["state"] },
    setState: () => {},
    selectedId: "",
    onOpen: () => {},
    canCreate: true,
    canUpdate: true,
    update: async () => null,
    create: async () => null,
    moveState: async () => null,
    total: 1,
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
        confirm={vi.fn(async () => false) as never}
        linkFor={() => null}
      >
        <KanbanView {...props} />
      </DataProvider>,
    );
  });
  await vi.waitFor(() => expect(asked.length).toBeGreaterThan(0));
}

describe("the order of a board's cards", () => {
  it("is the default order of the model while the person has not sorted", async () => {
    await draw([]);
    for (const a of asked) expect(a.order).toEqual([{ field: "ordered_on", dir: "desc" }]);
  });

  it("is the person's own sort when there is one", async () => {
    await draw([{ field: "number", dir: "asc" }]);
    for (const a of asked) expect(a.order).toEqual([{ field: "number", dir: "asc" }]);
  });
});
