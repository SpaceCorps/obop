// @vitest-environment jsdom
// New on a phone's list (U120): it is in the bar at the bottom, and no floating button is drawn for
// it, not even while the records are still on their way.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { ModelMeta, ModuleMeta, Row } from "./api.ts";
import type { App } from "./Chrome.tsx";
import { DataProvider } from "./data.tsx";
import { PHONE_QUERY } from "./media.ts";
import { ModelPage } from "./ModelPage.tsx";
import type { Route } from "./route.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const model = {
  name: "thing",
  description: "",
  fields: [{ name: "title", kind: "text", required: true, class: "none", description: "" }],
  actions: [],
  can_create: true,
  can_update: false,
  can_delete: false,
} as unknown as ModelMeta;

const route: Route = {
  app: "x",
  model: "thing",
  view: "list",
  id: "",
  tab: "",
  st: "",
  page: "",
  section: "",
  full: "",
  field: "",
  week: "",
};

let container: HTMLDivElement;
let root: Root;
/** Holds every answer back until it is called. */
let answer: () => void;
let rows: Row[];

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  localStorage.clear();
  rows = [];
  const held = new Promise<void>((done) => (answer = done));
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => {
      await held;
      return Response.json({ value: { rows, total: rows.length }, denied: [] });
    }),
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

const settle = async () => {
  for (let i = 0; i < 5; i++) await act(async () => new Promise((r) => setTimeout(r, 0)));
};
const floating = () => container.querySelector(".cp-fab");
const inBar = () => container.querySelector(".list-foot > .list-new");

async function show() {
  const module = { id: "x", name: "X", models: [model] } as unknown as ModuleMeta;
  const app: App = { id: "x", name: "X", color: "#000000", module };
  await act(async () => {
    root.render(
      <DataProvider
        token="t"
        modules={[module]}
        apps={[app]}
        notify={() => {}}
        confirm={async () => true}
        linkFor={() => null}
      >
        <ModelPage app={app} model={model} route={route} go={() => {}} />
      </DataProvider>,
    );
  });
  await settle();
}

describe("New on a phone's list page", () => {
  it("shows no floating button while the list loads, and New in the bar once it has", async () => {
    rows = [{ id: "a1", title: "Anna" }];
    await show();
    expect(floating()).toBeNull();
    expect(inBar()).toBeNull();
    answer();
    await settle();
    expect(inBar()).not.toBeNull();
    expect(floating()).toBeNull();
  });

  it("keeps the floating button on an empty list, which has no bar", async () => {
    await show();
    answer();
    await settle();
    expect(inBar()).toBeNull();
    expect(floating()).not.toBeNull();
  });
});
