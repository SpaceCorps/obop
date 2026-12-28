// @vitest-environment jsdom
// The "Withheld from you" bar and the record's quiet line (ModelPage) name only fields somebody may
// read: a secret field is withheld from everyone, its own administrator included (U020).
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { ModelMeta, ModuleMeta } from "./api.ts";
import type { App } from "./Chrome.tsx";
import { DataProvider } from "./data.tsx";
import { ModelPage } from "./ModelPage.tsx";
import type { Route } from "./route.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const field = (name: string, cls: string) => ({
  name,
  kind: "text",
  required: false,
  class: cls,
  description: "",
});

const order = {
  name: "thing",
  description: "",
  fields: [field("title", "none"), field("access_token", "secret"), field("cost", "confidential")],
  actions: [],
  can_create: true,
  can_update: true,
  can_delete: true,
} as unknown as ModelMeta;

const route: Route = {
  app: "x",
  model: "thing",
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

let container: HTMLDivElement;
let root: Root;
let denied: string[];

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  denied = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => Response.json({ value: { rows: [], total: 0 }, denied })),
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

const settle = () => act(async () => new Promise((r) => setTimeout(r, 0)));

async function open(id = ""): Promise<string> {
  const module = { id: "x", name: "X", models: [order] } as unknown as ModuleMeta;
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
        <ModelPage app={app} model={order} route={{ ...route, id }} go={() => {}} />
      </DataProvider>,
    );
  });
  for (let i = 0; i < 4; i++) await settle();
  return document.body.textContent ?? "";
}

const HIDDEN = "Some private fields are hidden from you";

describe("fields withheld from this person", () => {
  it("are named, except secret ones", async () => {
    denied = ["thing.access_token", "thing.cost"];
    const text = await open();
    expect(text).toContain("Withheld from you: Cost");
    expect(text).not.toContain("Access token");
  });

  it("say nothing when only secret ones are withheld", async () => {
    denied = ["thing.access_token"];
    const text = await open("new");
    expect(text).not.toContain("Withheld from you");
    expect(text).not.toContain(HIDDEN);
  });

  it("still say so in the record form when a readable one is withheld", async () => {
    denied = ["thing.access_token", "thing.cost"];
    const text = await open("new");
    expect(text).toContain(HIDDEN);
    expect(document.querySelector(".withheld")?.getAttribute("title")).toBe("Cost");
  });
});
