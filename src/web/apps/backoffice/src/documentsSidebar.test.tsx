// @vitest-environment jsdom
// Connecting a Google Drive is a set-up step: it stands in the Documents sidebar, where the Drive's
// page appears once it is connected, and not in the list's daily toolbar (U159).
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import { AppNav } from "./App.tsx";
import type { App } from "./Chrome.tsx";
import { folderState } from "./apps/documents/folders.ts";
import { appPages, type AppCtx, type AppPagesResult } from "./extensions.ts";
import "./registrations/documents.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const app = {
  id: "documents",
  name: "Documents",
  color: "#444",
  module: {
    id: "documents",
    name: "Documents",
    models: [{ name: "documents_document", fields: [{ name: "attachment", kind: "file" }] }],
  },
} as unknown as App;

let container: HTMLDivElement;
let root: Root;
let status: Record<string, boolean>;
let result: AppPagesResult;

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => Response.json(status)),
  );
  container = document.createElement("div");
  root = createRoot(container);
});
afterEach(async () => {
  await act(async () => root.unmount());
  vi.unstubAllGlobals();
});

function Probe({ token, of = app, st }: { token: string; of?: App; st?: string }) {
  result = appPages.documents!.use({
    app: of,
    ready: true,
    token,
    route: { app: "documents", model: "documents_document", st: st ?? "" },
    go: () => {},
  } as unknown as AppCtx);
  return null;
}

async function sidebar(s: Record<string, boolean>, token: string) {
  status = s;
  await act(async () => root.render(<Probe token={token} />));
  await act(async () => new Promise((r) => setTimeout(r, 0)));
  return (result.navMain ?? []).map((l) => [l.label, l.href]);
}

describe("the Documents sidebar", () => {
  it("offers to connect a Drive to who may set it up", async () => {
    expect(await sidebar({ may_configure: true, connected: false }, "admin")).toEqual([
      ["Connect Google Drive", "#/connectors/google_drive"],
    ]);
  });

  it("shows the Drive's page once connected, and nothing to who may neither", async () => {
    const connected = { may_configure: true, connected: true, may_browse: true };
    expect(await sidebar(connected, "reader")).toEqual([["Google Drive", "#/documents/drive"]]);
    expect(await sidebar({ connected: false }, "guest")).toEqual([]);
  });

  it("says when a folder is shown, so 'Documents' is not marked beside the folder", async () => {
    status = { connected: false };
    const models = [...app.module.models, { name: "documents_folder", fields: [] }];
    const filed = { ...app, module: { ...app.module, models } } as App;
    const st = folderState(["f1", "f2"]);
    const shown = async (at: string) => {
      await act(async () => root.render(<Probe token="t" of={filed} st={at} />));
      return result.treeCurrent;
    };
    expect(await shown(st)).toBe(true);
    expect(await shown("")).toBe(false);

    const link = () =>
      [...container.querySelectorAll("a")].find((a) => a.textContent === "Documents");
    const nav = (treeCurrent: boolean) =>
      act(async () =>
        root.render(
          <AppNav
            app={app}
            route={{ app: "documents", model: "documents_document", st } as never}
            current="documents_document"
            overview={false}
            user="u"
            treeCurrent={treeCurrent}
          />,
        ),
      );
    await nav(true);
    expect(link()!.getAttribute("aria-current")).toBeNull();
    await nav(false);
    expect(link()!.getAttribute("aria-current")).toBe("page");
  });
});
