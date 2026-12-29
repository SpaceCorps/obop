// @vitest-environment jsdom
// Printing a list (U176): every matching record, not the page on screen, with the list's columns,
// on the print sheet that is the only thing on paper.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { FieldMeta, ModelMeta, ModuleMeta, Row } from "../api.ts";
import { DataProvider } from "../data.tsx";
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
  fields: [
    field("name", { required: true }),
    field("party_size", { kind: "number" }),
    field("vip", { kind: "bool" }),
  ],
  actions: [],
};
const modules: ModuleMeta[] = [{ id: "events", name: "Events", models: [guest] }];
const all: Row[] = [
  { id: "a1", name: "Anna", party_size: 2, vip: true },
  { id: "a2", name: "Bo", party_size: 1, vip: false },
  { id: "a3", name: "Carla", party_size: 4, vip: false },
];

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
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
});

describe("Print on a list", () => {
  it("prints every matching record with the list's columns, then puts the sheet away", async () => {
    const printed: string[] = [];
    vi.stubGlobal("print", () => {
      const sheet = document.body.querySelector(":scope > .print-sheet.list-print")!;
      printed.push(
        [...sheet.querySelectorAll("tr")]
          .map((tr) => [...tr.children].map((c) => c.textContent).join("|"))
          .join(" / "),
      );
      expect(sheet.querySelector("h1")!.textContent).toBe("Attendees");
    });
    const props: ViewProps = {
      model: guest,
      title: "Attendees",
      fields: guest.fields,
      rows: all.slice(0, 1),
      state: emptyState(),
      setState: () => {},
      selectedId: "",
      onOpen: () => {},
      canCreate: true,
      canUpdate: false,
      update: async () => null,
      create: async () => null,
      moveState: async () => null,
      total: all.length,
      fetchAll: async () => ({ rows: all, total: all.length, truncated: false, cancelled: false }),
      canDelete: false,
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
    const button = [...container.querySelectorAll("button")].find(
      (b) => b.textContent?.trim() === "Print",
    )!;
    await act(async () => button.click());
    for (let i = 0; i < 5; i++)
      await act(async () => {
        await new Promise((done) => setTimeout(done, 0));
      });
    expect(printed).toEqual(["Name|Party size|Vip / Anna|2|Yes / Bo|1|No / Carla|4|No"]);
    await act(async () => void window.dispatchEvent(new Event("afterprint")));
    expect(document.body.querySelector(".list-print")).toBeNull();
  });

  it("is headed by the page's heading, with the search in the words of its chips", async () => {
    const heads: string[] = [];
    vi.stubGlobal("print", () => {
      const sheet = document.body.querySelector(":scope > .print-sheet.list-print")!;
      heads.push(
        `${sheet.querySelector("h1")!.textContent} / ${sheet.querySelector("p")!.textContent}`,
      );
    });
    const listed: ModelMeta = {
      ...guest,
      ui: { filter: [{ label: "Not erased", where: 'name != "[erased]"' }] },
    };
    const props: ViewProps = {
      model: listed,
      title: "Attendee",
      heading: "Attendees",
      fields: listed.fields,
      rows: all,
      state: { ...emptyState(), facets: [{ op: "isnot", f: "name", v: ["[erased]"] }] },
      setState: () => {},
      selectedId: "",
      onOpen: () => {},
      canCreate: true,
      canUpdate: false,
      update: async () => null,
      create: async () => null,
      moveState: async () => null,
      total: all.length,
      fetchAll: async () => ({ rows: all, total: all.length, truncated: false, cancelled: false }),
      canDelete: false,
      setDialog: () => {},
      newWith: () => {},
      drill: () => {},
    };
    await act(async () => {
      root.render(
        <DataProvider
          token="t"
          modules={[{ id: "events", name: "Events", models: [listed] }]}
          apps={[]}
          notify={() => {}}
          confirm={async () => true}
          linkFor={() => null}
        >
          <ListView {...props} />
        </DataProvider>,
      );
    });
    const button = [...container.querySelectorAll("button")].find(
      (b) => b.textContent?.trim() === "Print",
    )!;
    await act(async () => button.click());
    for (let i = 0; i < 5; i++)
      await act(async () => {
        await new Promise((done) => setTimeout(done, 0));
      });
    expect(heads).toEqual(["Attendees / Not erased"]);
    await act(async () => void window.dispatchEvent(new Event("afterprint")));
  });
});
