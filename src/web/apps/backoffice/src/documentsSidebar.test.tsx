// @vitest-environment jsdom
// Connecting a Google Drive is a set-up step: it stands in the Documents sidebar, where the Drive's
// page appears once it is connected, and not in the list's daily toolbar (U159).
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { App } from "./Chrome.tsx";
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

function Probe({ token }: { token: string }) {
  result = appPages.documents!.use({
    app,
    ready: true,
    token,
    route: { app: "documents", model: "documents_document" },
    go: () => {},
  } as unknown as AppCtx);
  return null;
}

async function sidebar(s: Record<string, boolean>, token: string) {
  status = s;
  await act(async () => root.render(<Probe token={token} />));
  await act(async () => new Promise((r) => setTimeout(r, 0)));
  return (result.navAfter ?? []).map((l) => [l.label, l.href]);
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
});
