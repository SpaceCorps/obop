// @vitest-environment jsdom
// The package's default filter (ModelPage) and the calendar (U185): what is still to come is the
// list's filter, not the calendar's, whose past days it would leave empty.
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { ModelMeta, ModuleMeta } from "./api.ts";
import type { App } from "./Chrome.tsx";
import { DataProvider } from "./data.tsx";
import { ModelPage } from "./ModelPage.tsx";
import type { Route } from "./route.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const visit = {
  name: "visit",
  description: "",
  fields: [
    { name: "title", kind: "text", required: true, class: "none", description: "" },
    { name: "day", kind: "date", required: true, class: "none", description: "" },
    {
      name: "state",
      kind: "select",
      options: ["open", "done"],
      required: true,
      class: "none",
      description: "",
    },
  ],
  actions: [],
  can_create: false,
  can_update: false,
  can_delete: false,
  ui: {
    default_view: "calendar",
    calendar: { start: "day" },
    default_filter: "Coming up",
    filter: [{ label: "Coming up", where: "day >= today" }],
  },
} as unknown as ModelMeta;

const route: Route = {
  app: "x",
  model: "visit",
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
let at: Route;

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  localStorage.clear();
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(new Date("2026-12-24T12:00:00Z"));
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => Response.json({ value: { rows: [], total: 0, groups: [] }, denied: [] })),
  );
  container = document.body.appendChild(document.createElement("div"));
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

function Page({ app }: { app: App }) {
  const [current, setCurrent] = useState(route);
  at = current;
  return (
    <ModelPage app={app} model={visit} route={current} go={(r) => setCurrent({ ...route, ...r })} />
  );
}

const settle = () => act(async () => new Promise((r) => setTimeout(r, 0)));

async function mount() {
  const module = { id: "x", name: "X", models: [visit] } as unknown as ModuleMeta;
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
        <Page app={app} />
      </DataProvider>,
    );
  });
  await settle();
}

/** The view switcher of the desktop control panel. */
async function choose(view: "List" | "Calendar") {
  const button = [...container.querySelectorAll("button")].find(
    (b) => b.textContent === view || b.getAttribute("aria-label") === view,
  )!;
  await act(async () => {
    button.click();
  });
  await settle();
}

describe("the default filter of a model whose home is the calendar", () => {
  it("is left out there, applies on the list and leaves with the person again", async () => {
    await mount();
    expect(at.st).toBe("");
    await choose("List");
    expect(at.st).toContain('"day"');
    await choose("Calendar");
    expect(at.st).toBe("");
    await choose("List");
    expect(at.st).toContain('"day"');
  });

  it("stays away once the person has taken it off the list", async () => {
    await mount();
    await choose("List");
    const remove = container.querySelector<HTMLButtonElement>('[aria-label^="Remove filter"]')!;
    await act(async () => {
      remove.click();
    });
    await settle();
    expect(at.st).toBe("");
    await choose("Calendar");
    await choose("List");
    expect(at.st).toBe("");
  });
});

describe("a default filter that is not about days", () => {
  const before = { filter: visit.ui!.filter, preset: visit.ui!.default_filter };
  beforeEach(() => {
    visit.ui!.filter = [{ label: "Named", where: "state != done" }];
    visit.ui!.default_filter = "Named";
  });
  afterEach(() => {
    visit.ui!.filter = before.filter;
    visit.ui!.default_filter = before.preset;
  });

  it("applies on the calendar as on the list", async () => {
    await mount();
    expect(at.st).toContain('"state"');
    await choose("List");
    expect(at.st).toContain('"state"');
    await choose("Calendar");
    expect(at.st).toContain('"state"');
  });
});
