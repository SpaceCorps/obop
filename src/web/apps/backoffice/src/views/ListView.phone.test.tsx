// @vitest-environment jsdom
// New on a phone (U120): the list draws it in the bar at its bottom edge, and the floating button
// of the control panel, which lay on the amounts, is hidden there.
import { readFileSync } from "node:fs";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { FieldMeta, ModelMeta, ModuleMeta, Row } from "../api.ts";
import { DataProvider } from "../data.tsx";
import { PHONE_QUERY } from "../media.ts";
import { emptyState } from "../query.ts";
import { ListView } from "./ListView.tsx";
import type { ViewProps } from "./types.ts";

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
const guest: ModelMeta = {
  name: "attendee",
  description: "",
  can_create: true,
  can_update: true,
  can_delete: true,
  fields: [field("name", { required: true }), field("party_size", { kind: "number" })],
  actions: [],
};
const modules: ModuleMeta[] = [{ id: "events", name: "Events", models: [guest] }];
const rows: Row[] = [{ id: "a1", name: "Anna", party_size: 2 }];

let container: HTMLDivElement;
let root: Root;

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  localStorage.clear();
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => new Response(JSON.stringify({ value: { rows: [], total: 0 } }))),
  );
  vi.stubGlobal("matchMedia", (query: string) => ({
    matches: query === PHONE_QUERY,
    addEventListener: () => {},
    removeEventListener: () => {},
  }));
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
});

describe("ticked records on a phone", () => {
  it("say their number beside All and keep the actions on a line below Done", async () => {
    const props: ViewProps = {
      model: guest,
      title: "Attendees",
      fields: guest.fields,
      rows,
      state: emptyState(),
      setState: () => {},
      selectedId: "",
      onOpen: () => {},
      canCreate: true,
      canUpdate: false,
      update: async () => null,
      create: async () => null,
      moveState: async () => null,
      total: 1,
      fetchAll: async () => ({ rows, total: 1, truncated: false, cancelled: false }),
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
          notify={() => {}}
          confirm={async () => true}
          linkFor={() => null}
        >
          <ListView {...props} />
        </DataProvider>,
      );
    });
    const button = (name: string) =>
      [...container.querySelectorAll<HTMLButtonElement>(".listbar button")].find(
        (b) => b.textContent === name,
      )!;
    await act(async () => button("Select").click());
    await act(async () =>
      container.querySelector<HTMLInputElement>("tbody input[type=checkbox]")!.click(),
    );
    const bar = container.querySelector(".listbar")!;
    const actions = bar.querySelector(".bulkbar")!;
    expect(bar.querySelector(":scope > strong")!.textContent).toBe("1 selected");
    expect(actions.querySelector("strong")).toBeNull();
    expect(actions.querySelector("button[aria-label='Delete']")).not.toBeNull();
    // Done comes before the actions, in the order they are read and tabbed to.
    expect(button("Done").compareDocumentPosition(actions)).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
    const styles = (name: string) => readFileSync(new URL(name, import.meta.url), "utf8");
    expect(styles("../list.css")).toMatch(/\.listview\.phone \.bulkbar\s*\{\s*flex-basis: 100%;/);
  });
});

describe("New on a phone's list", () => {
  it("sits in the bar at the bottom, beside the pager", async () => {
    const made: unknown[] = [];
    const props: ViewProps = {
      model: guest,
      title: "Attendees",
      fields: guest.fields,
      rows,
      state: emptyState(),
      setState: () => {},
      selectedId: "",
      onOpen: () => {},
      canCreate: true,
      canUpdate: false,
      update: async () => null,
      create: async () => null,
      moveState: async () => null,
      total: 30,
      fetchAll: async () => ({ rows, total: 30, truncated: false, cancelled: false }),
      canDelete: false,
      setDialog: () => {},
      newWith: (d) => made.push(d),
      drill: () => {},
      pager: { offset: 0, limit: 25, busy: false, setOffset: () => {}, setLimit: () => {} },
    };
    await act(async () => {
      root.render(
        <DataProvider
          token="t"
          modules={modules}
          apps={[]}
          notify={() => {}}
          confirm={async () => true}
          linkFor={() => null}
        >
          <ListView {...props} />
        </DataProvider>,
      );
    });
    const foot = container.querySelector(".listview > .list-foot")!;
    expect(foot.querySelector(".pager")).not.toBeNull();
    const add = foot.querySelector<HTMLButtonElement>("button[aria-label='New']")!;
    await act(async () => add.click());
    expect(made).toEqual([{}]);
  });

  it("hides the floating button where the bar has one, and on a board column with Add", () => {
    const css = (name: string) => readFileSync(new URL(name, import.meta.url), "utf8");
    expect(css("../list.css")).toMatch(
      /\.main:has\(\.listview > \.list-foot\) > \.controlpanel > \.cp-fab\s*\{\s*display: none;/,
    );
    expect(css("../kanban.css")).toMatch(
      /\.main:has\(\.kanban\.phone \.kadd\) > \.controlpanel > \.cp-fab\s*\{\s*display: none;/,
    );
  });
});
