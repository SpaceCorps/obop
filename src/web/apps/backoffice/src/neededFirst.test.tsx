// @vitest-environment jsdom
// An app that is empty leads first to what its records cannot be made without (U164): a
// manufacturing order needs a bill of materials.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { FieldMeta, ModelMeta, ModuleMeta } from "./api.ts";
import { AppOverview } from "./AppOverview.tsx";
import type { App } from "./Chrome.tsx";
import { DataProvider } from "./data.tsx";
import { ModelPage } from "./ModelPage.tsx";
import type { Route } from "./route.ts";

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
const model = (name: string, fields: FieldMeta[], can_create = true): ModelMeta => ({
  name,
  description: "",
  can_create,
  can_update: true,
  can_delete: true,
  fields,
  actions: [],
});
const order = model("manufacturing_order", [
  field("name", { required: true }),
  field("bom_id", { kind: "ref", to: "manufacturing_bom", required: true }),
]);

let container: HTMLDivElement;
let root: Root;

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  location.hash = "";
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => Response.json({ value: { rows: [], groups: [], total: 0 }, denied: [] })),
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

async function show(page: "list" | "overview", mayMakeBills = true) {
  const bill = model("manufacturing_bom", [field("name", { required: true })], mayMakeBills);
  const module_: ModuleMeta = { id: "manufacturing", name: "Manufacturing", models: [order, bill] };
  const app: App = { id: "manufacturing", name: "Manufacturing", color: "#000", module: module_ };
  const route = { app: app.id, model: order.name, view: "", id: "" } as Route;
  await act(async () => {
    root.render(
      <DataProvider
        token="t"
        modules={[module_]}
        apps={[app]}
        notify={() => {}}
        confirm={async () => true}
        linkFor={() => null}
      >
        {page === "list" ? (
          <ModelPage
            app={app}
            model={order}
            route={{ ...route, tab: "", st: "", page: "", full: "" }}
            go={() => {}}
          />
        ) : (
          <AppOverview
            app={app}
            route={{ ...route, tab: "", st: "", page: "", full: "" }}
            go={() => {}}
          />
        )}
      </DataProvider>,
    );
  });
  for (let i = 0; i < 5; i++) await act(async () => new Promise((r) => setTimeout(r, 0)));
  return container.textContent ?? "";
}

const button = (label: RegExp) =>
  [...container.querySelectorAll("button")].find((b) => label.test(b.textContent ?? ""));

describe("an app with nothing to make an order from", () => {
  it("says on the empty list what comes first, and makes it", async () => {
    expect(await show("list")).toContain("first, and there is none yet.");
    await act(async () => button(/^Create the first bom/i)!.click());
    expect(location.hash).toBe("#/manufacturing/manufacturing_bom?id=new");
  });

  it("only says so to someone who may not make it", async () => {
    expect(await show("list", false)).toContain("first, and there is none yet.");
    expect(button(/^Create the first/)).toBeUndefined();
  });

  it("starts the overview with the bill, not with 'Nothing waits for you here.'", async () => {
    const text = await show("overview");
    expect(text).not.toContain("Nothing waits for you here.");
    expect(button(/^New bom/i)).toBeTruthy();
    expect(button(/^Create the first bom/i)).toBeTruthy();
  });
});
