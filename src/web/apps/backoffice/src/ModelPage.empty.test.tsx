// @vitest-environment jsdom
// The words of an empty list (ModelPage): who sees only their own records (U089), and who cannot
// create any (U234).
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { ModelMeta, ModuleMeta } from "./api.ts";
import { TripsPage } from "./apps/mileage/TripsPage.tsx";
import type { App } from "./Chrome.tsx";
import { DataProvider } from "./data.tsx";
import { registerRecordExtension } from "./extensions.ts";
import { ModelPage } from "./ModelPage.tsx";
import type { Route } from "./route.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const model = (extra: Partial<ModelMeta>) =>
  ({
    name: "thing",
    description: "",
    fields: [{ name: "title", kind: "text", required: true, class: "none", description: "" }],
    actions: [],
    can_create: false,
    can_update: false,
    can_delete: false,
    ...extra,
  }) as unknown as ModelMeta;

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

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => Response.json({ value: { rows: [], total: 0 }, denied: [] })),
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

async function emptyPage(
  extra: Partial<ModelMeta>,
  at: Partial<Route> = {},
  Page: typeof ModelPage = ModelPage,
): Promise<string> {
  const m = model(extra);
  const module = { id: "x", name: "X", models: [m] } as unknown as ModuleMeta;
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
        <Page app={app} model={m} route={{ ...route, ...at }} go={() => {}} />
      </DataProvider>,
    );
  });
  for (let i = 0; i < 3; i++) await settle();
  return container.textContent ?? "";
}

const OWN = "You see only the records that are yours or shared with you.";
const FIRST = "Create the first one, or bring them in from a spreadsheet.";
const NOBODY =
  "Nobody has added one yet. You can see them here, but adding one needs another permission.";

describe("the empty list", () => {
  it("says who sees only their own records that they do, and not who sees all of them", async () => {
    const access = { sees_all: false };
    const some = await emptyPage({ access, can_create: true, can_bulk_create: true });
    expect(some).toContain(OWN);
    const all = await emptyPage({
      access: { sees_all: true },
      can_create: true,
      can_bulk_create: true,
    });
    expect(all).not.toContain(OWN);
    expect(all).toContain(FIRST);
  });

  it("does not promise records to someone who cannot create any", async () => {
    const text = await emptyPage({ can_create: false });
    expect(text).toContain(NOBODY);
    expect(text).not.toContain("Records you create show up here");
  });

  it("says where trips come from, not that adding one needs a permission", async () => {
    const text = await emptyPage({ name: "mileage_trip", can_create: true }, {}, TripsPage);
    expect(text).toContain("Trips are recorded by the Mileage app on a phone");
    expect(text).not.toContain(NOBODY);
    expect(text).not.toContain("Create the first");
  });

  it("offers the first record by the noun an app gives it, not by its name (U201)", async () => {
    registerRecordExtension("named_thing", { noun: () => "Quotation" });
    const text = await emptyPage({ name: "named_thing", can_create: true });
    expect(text).toContain("Create the first quotation");
  });
});

describe("an empty board", () => {
  const stages = {
    fields: [
      {
        name: "stage",
        kind: "select",
        required: false,
        class: "none",
        description: "",
        options: ["new", "done"],
      },
    ],
  } as unknown as Partial<ModelMeta>;

  it("offers no Group by while there is nothing to group (U097)", async () => {
    expect(await emptyPage(stages, { view: "kanban" })).not.toContain("Group by");
  });

  it("keeps Group by where a search is what leaves it empty (U097)", async () => {
    const st = JSON.stringify({ q: [{ op: "is", f: "stage", v: ["new"] }] });
    expect(await emptyPage(stages, { view: "kanban", st })).toContain("Group by");
  });
});
