// @vitest-environment jsdom
// Files into Documents (U153): the list has Upload; one file opens the new form with it, several are
// asked about once and added one by one, and a file dropped elsewhere is not opened by the browser.
import { act, StrictMode, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { ModelMeta, ModuleMeta } from "../../api.ts";
import type { App } from "../../Chrome.tsx";
import { DataProvider } from "../../data.tsx";
import { modelPageOf } from "../../extensions.ts";
import "../../registrations/documents.tsx";
import type { Go, Route } from "../../route.ts";
import { useFileDropGuard } from "../fileDrops.ts";

const uploads: string[] = [];
vi.mock("../../blobs.ts", async (original) => ({
  ...(await original<object>()),
  uploadBlob: (_token: string, target: string, file: File) => {
    uploads.push(`${target} ${file.name}`);
    const refused = file.name.startsWith("big");
    const r = refused ? { error: "", status: 429 } : { ok: { id: `b-${file.name}` } };
    return { promise: Promise.resolve(r), abort: () => {} };
  },
}));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const field = (name: string, kind = "text", more: object = {}) => ({
  name,
  kind,
  required: false,
  class: "none",
  description: "",
  ...more,
});

const document_ = {
  name: "documents_document",
  plural: "Documents",
  description: "",
  fields: [
    field("title", "text", { required: true }),
    field("folder_id", "text"),
    field("kind", "select", { options: ["contract", "report"], required: true }),
    field("confidentiality", "select", { options: ["internal", "confidential"] }),
    field("attachment", "file", { model: "documents_document" }),
  ],
  actions: [],
  can_create: true,
  can_update: true,
  can_delete: true,
} as unknown as ModelMeta;

const posted: Record<string, unknown>[] = [];
let container: HTMLDivElement;
let root: Root;

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  uploads.length = 0;
  posted.length = 0;
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      const path = new URL(url, "http://localhost").pathname;
      if (path === "/api/documents_document/create") {
        posted.push(JSON.parse(String(init!.body)) as Record<string, unknown>);
        return Response.json({ value: { id: `d${posted.length}` }, denied: [] });
      }
      return Response.json({ value: { rows: [], total: 0 }, denied: [] });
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

const start: Route = {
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

function Page() {
  const [route, setRoute] = useState(start);
  const go: Go = (r) => setRoute((x) => ({ ...x, ...r }));
  useFileDropGuard();
  const module = { id: "documents", name: "Documents", models: [document_] } as ModuleMeta;
  const app: App = { id: "documents", name: "Documents", color: "#000000", module };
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
      <Documents app={app} model={document_} route={route} go={go} />
    </DataProvider>
  );
}

async function open(strict = false) {
  await act(async () =>
    root.render(
      strict ? (
        <StrictMode>
          <Page />
        </StrictMode>
      ) : (
        <Page />
      ),
    ),
  );
  await settle();
}

const file = (name: string) => new File(["x"], name, { type: "application/pdf" });
const input = () => container.querySelector<HTMLInputElement>('input[type="file"][multiple]')!;

async function choose(...files: File[]) {
  Object.defineProperty(input(), "files", { configurable: true, value: files });
  await act(async () => input().dispatchEvent(new Event("change", { bubbles: true })));
  await settle();
}

const dialog = () => document.querySelector<HTMLElement>('[role="dialog"]')!;
/** The dialog of several files is loaded on demand. */
const opened = async (text: string) => {
  await vi.waitFor(() => expect(dialog()?.textContent).toContain(text), { timeout: 20_000 });
  await settle();
};
const button = (within: ParentNode, label: string) =>
  [...within.querySelectorAll("button")].find((b) => b.textContent === label)!;

function drop(target: Element, type: string, files: File[] = []): Event {
  const e = new Event(type, { bubbles: true, cancelable: true });
  Object.defineProperty(e, "dataTransfer", {
    value: { types: ["Files"], files, dropEffect: "none" },
  });
  act(() => {
    target.dispatchEvent(e);
  });
  return e;
}

describe("uploading into Documents", () => {
  it("has a button, and one file opens the new form with it", async () => {
    await open();
    expect(button(container, "Upload")).toBeTruthy();
    await choose(file("Lease_2026.pdf"));
    expect(uploads).toEqual(["documents_document.attachment Lease_2026.pdf"]);
    const title = [...document.querySelectorAll("input")].find((i) => i.value === "Lease 2026");
    expect(title).toBeTruthy();
    expect(posted).toEqual([]);
    // A field takes one file, and says so when more are dropped on it.
    drop(document.querySelector(".blobfield")!, "drop", [file("x.pdf"), file("y.pdf")]);
    await settle();
    expect(document.body.textContent).toContain("Only one file fits here, so the first was added.");
    expect(uploads).toHaveLength(2);
  });

  it("asks once about several files and adds a document for each", async () => {
    await open();
    await choose(file("one.pdf"), file("big.pdf"));
    await opened("one.pdf");
    expect(dialog().textContent).toContain("Upload documents");
    act(() => button(dialog(), "Upload").click());
    await settle();
    // The kind has no preset: nothing is sent before it is chosen.
    expect(uploads).toEqual([]);
    const kind = dialog().querySelector<HTMLSelectElement>("#up-kind")!;
    await act(async () => {
      const set = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value")!.set!;
      set.call(kind, "report");
      kind.dispatchEvent(new Event("change", { bubbles: true }));
    });
    act(() => button(dialog(), "Upload").click());
    await settle();
    expect(posted).toEqual([
      {
        kind: "report",
        confidentiality: "internal",
        title: "one",
        attachment: "b-one.pdf",
      },
    ]);
    expect(dialog().textContent).toContain("Added");
    expect(dialog().textContent).toContain("Too many uploads.");
    expect(button(dialog(), "Try again")).toBeTruthy();
  });

  it("sends them in React's strict mode too, which mounts the dialog twice", async () => {
    await open(true);
    await choose(file("one.pdf"), file("two.pdf"));
    await opened("two.pdf");
    const kind = dialog().querySelector<HTMLSelectElement>("#up-kind")!;
    await act(async () => {
      const set = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value")!.set!;
      set.call(kind, "report");
      kind.dispatchEvent(new Event("change", { bubbles: true }));
    });
    act(() => button(dialog(), "Upload").click());
    await settle();
    expect(posted.map((b) => b.title)).toEqual(["one", "two"]);
  });

  it("takes files dropped on the page and never lets the browser open them", async () => {
    await open();
    const page = container.querySelector("section")!;
    expect(drop(page, "dragover").defaultPrevented).toBe(true);
    // On a card of its own, so the rows behind the veil do not run through the words.
    expect(container.querySelector(".drop-zone > .panel")?.textContent).toBe(
      "Drop files to add documents",
    );
    expect(drop(page, "drop", [file("a.pdf"), file("b.pdf")]).defaultPrevented).toBe(true);
    await opened("b.pdf");
    // With a dialog open nothing is taken, and the browser still does not open the file.
    expect(drop(dialog(), "drop", [file("c.pdf")]).defaultPrevented).toBe(true);
    await settle();
    expect(dialog().textContent).not.toContain("c.pdf");
  });
});
