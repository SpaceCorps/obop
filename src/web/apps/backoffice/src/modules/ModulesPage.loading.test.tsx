// @vitest-environment jsdom
// While the Modules page loads it shows no counts, and a healthy "Package health" stands below the
// cards, so nothing moves them when it arrives (U049). A missing package stays above them.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import { ModulesPage } from "./ModulesPage.tsx";
import { useModulesView } from "./view.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const equipment = {
  id: "equip",
  name: "Equipment",
  version: "0.1.0",
  source: "upload",
  contents: {
    models: [],
    groups: [],
    approval_steps: [],
    data_classes: {},
    fields: 0,
    personal_data_fields: 0,
  },
};

let container: HTMLDivElement;
let root: Root;
let notLoaded: unknown[];
/** The installed list answers once this is called. */
let release: () => void;

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  notLoaded = [];
  const held = new Promise<void>((done) => (release = done));
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string) => {
      const ok = (value: unknown) => Response.json({ value, denied: [] });
      if (url.includes("module/list")) {
        await held;
        return ok([equipment]);
      }
      if (url.includes("not_loaded")) return ok({ not_loaded: notLoaded });
      return ok([]);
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

function Harness() {
  const view = useModulesView({
    token: "t",
    enabled: true,
    meta: [],
    route: { tab: "installed", id: "", panel: "" } as never,
    go: () => {},
    notify: () => {},
    onChanged: () => {},
  });
  return <ModulesPage view={view} guideHref="#/guide" goBuild={() => {}} />;
}

const settle = async () => act(async () => new Promise((r) => setTimeout(r, 0)));
const render = async () => {
  await act(async () => root.render(<Harness />));
  await settle();
};
const counts = () => [...container.querySelectorAll(".tab-count")].map((c) => c.textContent);
const health = () => container.querySelector(".mods-health")!;
const list = () => container.querySelector("ul.mod-grid")!;
/** Whether `a` comes before `b` in the page. */
const before = (a: Element, b: Element) =>
  !!(a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING);

describe("the Modules page while it loads", () => {
  it("shows no counts until the lists are there, and then the healthy line below the cards", async () => {
    await render();
    expect(counts()).toEqual([]);
    await act(async () => release());
    await settle();
    expect(counts()).toEqual(["1", "0", "0"]);
    expect(before(list(), health())).toBe(true);
  });

  it("keeps a missing package above the cards", async () => {
    notLoaded = [{ id: "probe", name: "Probe", version: "0.1.0", reason: "switched off" }];
    await render();
    await act(async () => release());
    await settle();
    expect(before(health(), list())).toBe(true);
  });
});
