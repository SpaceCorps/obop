// @vitest-environment jsdom
// Browsing Documents by folder (U155): the tree in the sidebar, a folder that lists everything below
// it, and a new document that starts in the folder shown.
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { ModelMeta, ModuleMeta, Row } from "../../api.ts";
import type { App } from "../../Chrome.tsx";
import { DataProvider } from "../../data.tsx";
import { modelPageOf, useAppPages } from "../../extensions.ts";
import "../../registrations/documents.tsx";
import type { Go, Route } from "../../route.ts";
import { encodeState } from "../../query.ts";
import { childrenOf, chosenFolder, folderState, subtree, wholeFolder } from "./folders.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const folders: Row[] = [
  { id: "safety", name: "Safety" },
  { id: "contracts", name: "Contracts" },
  { id: "suppliers", name: "Suppliers", parent_id: "contracts" },
  { id: "premises", name: "Premises", parent_id: "contracts" },
  { id: "certificates", name: "Certificates", parent_id: "safety" },
];

/** A folder's search with a second condition beside it. */
const narrowed = (ids: string[]) =>
  encodeState({
    facets: [
      { op: "is", f: "folder_id", v: ids },
      { op: "is", f: "title", v: ["Lease"] },
    ],
    group: [],
  });

describe("the folders", () => {
  const children = childrenOf(folders);

  it("are a tree by name, and a folder's search names everything below it", () => {
    expect(children.get("")!.map((f) => f.name)).toEqual(["Contracts", "Safety"]);
    expect(subtree("contracts", children)).toEqual(["contracts", "premises", "suppliers"]);
    const st = folderState(subtree("contracts", children));
    expect(chosenFolder(st, children)).toBe("contracts");
    expect(chosenFolder(folderState(["certificates"]), children)).toBe("certificates");
    expect(chosenFolder(folderState(["safety", "premises"]), children)).toBe("");
    expect(chosenFolder("", children)).toBe("");
  });

  it("are shown whole only by a search that is the folder and everything below it", () => {
    const ids = subtree("contracts", children);
    expect(wholeFolder(folderState(ids), children)).toBe("contracts");
    expect(wholeFolder(folderState(["certificates"]), children)).toBe("certificates");
    // Without its sub-folders, or narrowed by something else, an empty list says nothing of it.
    expect(wholeFolder(folderState(["contracts"]), children)).toBe("");
    expect(wholeFolder(narrowed(ids), children)).toBe("");
    expect(wholeFolder("", children)).toBe("");
  });

  it("survive a loop of parents", () => {
    const loop = childrenOf([
      { id: "a", name: "A", parent_id: "b" },
      { id: "b", name: "B", parent_id: "a" },
    ]);
    expect(subtree("a", loop)).toEqual(["a", "b"]);
  });
});

const field = (name: string, kind = "text", more: object = {}) => ({
  name,
  kind,
  required: false,
  class: "none",
  description: "",
  ...more,
});
const model = (name: string, fields: object[]) =>
  ({
    name,
    description: "",
    fields,
    actions: [],
    can_create: true,
    can_update: true,
    can_delete: true,
  }) as unknown as ModelMeta;
const documentModel = model("documents_document", [
  field("title"),
  field("folder_id", "ref", { to: "documents_folder" }),
  field("attachment", "file", { model: "documents_document" }),
]);
const folderModel = model("documents_folder", [field("name"), field("parent_id")]);
const module = {
  id: "documents",
  name: "Documents",
  models: [documentModel, folderModel],
} as ModuleMeta;
const app: App = { id: "documents", name: "Documents", color: "#000000", module };

let container: HTMLDivElement;
let root: Root;

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      const path = new URL(url, "http://localhost").pathname;
      const body = init?.body ? (JSON.parse(String(init.body)) as Record<string, unknown>) : {};
      const reply = (value: unknown) => Response.json({ value, denied: [] });
      if (path === "/api/documents_document/search" && body.aggregate)
        return reply({
          groups: [
            { key: { folder_id: "suppliers" }, count: 2 },
            { key: { folder_id: "contracts" }, count: 1 },
          ],
          total: 3,
        });
      if (path === "/api/documents_folder/search")
        return reply({ rows: folders, total: folders.length });
      return reply({ rows: [], total: 0 });
    }),
  );
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
});

const settle = async () => {
  for (let i = 0; i < 8; i++) await act(async () => new Promise((r) => setTimeout(r, 0)));
};

const route: Route = {
  app: "documents",
  model: "documents_document",
  view: "",
  id: "",
  tab: "",
  st: "",
  page: "",
  section: "",
  full: "",
  field: "",
  week: "",
};

/** The sidebar tree and the list, as the shell draws them for the route. */
function Screen({ st }: { st: string }) {
  const [r, setRoute] = useState({ ...route, st });
  const go: Go = (x) => setRoute((y) => ({ ...y, ...x }));
  const ext = useAppPages({ app, route: r, go, token: "t", email: "ann", ready: true });
  const Documents = modelPageOf("documents_document")!;
  return (
    <DataProvider
      token="t"
      modules={[module]}
      apps={[app]}
      notify={() => {}}
      confirm={async () => true}
      linkFor={() => null}
    >
      <nav className="sidebar">{ext.navTree}</nav>
      <Documents app={app} model={documentModel} route={r} go={go} />
    </DataProvider>
  );
}

describe("the sidebar of Documents", () => {
  it("lists the folders with what is in them and below", async () => {
    await act(async () => root.render(<Screen st="" />));
    await settle();
    const links = [...container.querySelectorAll(".sidebar a")];
    expect(links.map((a) => a.textContent)).toEqual([
      "Contracts3",
      "Premises",
      "Suppliers2",
      "Safety",
      "Certificates",
    ]);
    const children = childrenOf(folders);
    expect(links[0]!.getAttribute("href")).toBe(
      `#/documents/documents_document?st=${encodeURIComponent(folderState(subtree("contracts", children)))}`,
    );
  });

  it("does not call a folder empty when a filter hides what is in it", async () => {
    const children = childrenOf(folders);
    await act(async () => root.render(<Screen st={narrowed(subtree("contracts", children))} />));
    await settle();
    expect(container.textContent).toContain("No matches");
    expect(container.textContent).not.toContain("Nothing in Contracts");
  });

  it("starts a new document in the folder shown", async () => {
    const children = childrenOf(folders);
    await act(async () => root.render(<Screen st={folderState(subtree("contracts", children))} />));
    await settle();
    expect(container.textContent).toContain("Nothing in Contracts or its sub-folders yet");
    act(() =>
      [...container.querySelectorAll("button")]
        .find((b) => b.textContent === "Add document")!
        .click(),
    );
    await settle();
    const folder = document.querySelector<HTMLInputElement>("#f-documents_document-folder_id");
    expect(folder?.value).toBe("Contracts");
  });
});
