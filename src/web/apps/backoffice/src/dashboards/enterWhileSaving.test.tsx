// @vitest-environment jsdom
// The forms of a tile and of a dashboard, opened from the real Dashboards app: Enter while one is
// being saved sends nothing more, and after a refusal the person can try again.
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { ModelMeta, ModuleMeta, Row } from "../api.ts";
import type { App } from "../Chrome.tsx";
import { DataProvider } from "../data.tsx";
import type { Route } from "../route.ts";
import { DashboardsApp } from "./DashboardsApp.tsx";
import { BOARD } from "./route.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const model = (name: string): ModelMeta => ({
  name,
  description: "",
  can_create: true,
  can_update: true,
  can_delete: true,
  fields: [
    {
      name: "title",
      kind: "text",
      description: "",
      class: "none",
      personal_data: false,
      required: true,
    },
  ],
  actions: [],
});
const module: ModuleMeta = {
  id: "dashboards",
  name: "Dashboards",
  models: [model("dashboards_dashboard"), model("dashboards_widget"), model("projects_task")],
};
const app = { id: "dashboards", name: "Dashboards", module } as App;

let tables: Record<string, Row[]>;
/** Every command that saves something, in order, with the title it was sent. */
let sent: [string, unknown][];
let refuse: string;
/** Set while the answers to what is saved are held back. */
let hold: Promise<void> | undefined;
let container: HTMLDivElement;
let root: Root;

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  localStorage.clear();
  tables = {
    dashboards_dashboard: [{ id: "b1", title: "Overview", owner: "me", shared: true }],
    dashboards_widget: [
      {
        id: "w1",
        dashboard_id: "b1",
        title: "Tasks",
        kind: "kpi",
        model_name: "projects_task",
        aggregate: "count",
      },
    ],
  };
  sent = [];
  refuse = "";
  hold = undefined;
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      const path = /\/api\/([\w/]+)/.exec(String(url))![1]!;
      const [name, verb] = path.split("/") as [string, string];
      const rows = (tables[name] ??= []);
      if (verb !== "create" && verb !== "update")
        return Response.json({ value: { rows, total: rows.length }, denied: [] });
      const body = JSON.parse(String(init?.body)) as Row;
      sent.push([path, body.title]);
      const why = refuse;
      await hold;
      if (why) return Response.json({ error: why }, { status: 400 });
      const row = { ...body, id: body.id ?? `new${rows.length}` };
      tables[name] = [...rows.filter((r) => r.id !== row.id), row];
      return Response.json({ value: row, denied: [] });
    }),
  );
  container = document.body.appendChild(document.createElement("div"));
  root = createRoot(container);
});
afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
});

const settle = async () => {
  for (let i = 0; i < 6; i++) await act(async () => new Promise((done) => setTimeout(done, 0)));
};
function Page() {
  const [route, go] = useState({ app: app.id, model: BOARD, id: "b1", view: "edit" } as Route);
  return (
    <DashboardsApp
      app={app}
      route={route}
      go={(to) => go((now) => ({ ...now, ...to }))}
      owner="me"
    />
  );
}
const named = (name: string) =>
  [...document.querySelectorAll("button")].find(
    (b) => (b.getAttribute("aria-label") ?? b.textContent?.trim()) === name,
  )!;
const form = () => document.querySelector<HTMLFormElement>("form.wform");
const alert = () => document.querySelector("[role=dialog] [role=alert]")?.textContent ?? null;

async function open(button: string) {
  await act(async () =>
    root.render(
      <DataProvider
        token="t"
        modules={[module]}
        apps={[app]}
        notify={() => {}}
        confirm={async () => true}
        linkFor={() => null}
      >
        <Page />
      </DataProvider>,
    ),
  );
  await settle();
  await act(async () => named(button).click());
  await settle();
}
/** Types over the title, in the form of a tile or of a dashboard. */
async function type(title: string) {
  const box = [...form()!.querySelectorAll("label")].find((l) =>
    l.textContent?.startsWith("Title"),
  )!.control as HTMLInputElement;
  const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
  await act(async () => {
    set.call(box, title);
    box.dispatchEvent(new Event("input", { bubbles: true }));
  });
}
/** What Enter in the title does in a browser, so many times before the screen is drawn again. */
async function enter(times = 1) {
  const at = form()!;
  await act(async () => {
    for (let i = 0; i < times; i++) at.requestSubmit();
  });
  await settle();
}

describe.each([
  { what: "a new dashboard", button: "New dashboard", path: "dashboards_dashboard/create" },
  { what: "the details of a dashboard", button: "Details", path: "dashboards_dashboard/update" },
  { what: "a tile", button: "Edit Tasks", path: "dashboards_widget/update" },
])("Enter while $what is being saved", ({ button, path }) => {
  it("saves it once", async () => {
    let answer = () => {};
    hold = new Promise((done) => (answer = done));
    await open(button);
    await type("Sales");
    await enter();
    await enter();
    await type("Sales 2");
    await enter();
    expect(sent).toEqual([[path, "Sales"]]);
    answer();
    await settle();
    expect(sent).toEqual([[path, "Sales"]]);
    expect(form()).toBeNull();
  });

  it("saves it once when the second Enter comes before the button is drawn busy", async () => {
    await open(button);
    await type("Sales");
    await enter(2);
    expect(sent).toEqual([[path, "Sales"]]);
  });

  it("lets the person try again after a refusal", async () => {
    refuse = "The title is taken";
    await open(button);
    await type("Sales");
    await enter();
    expect(alert()).toContain("The title is taken");
    refuse = "";
    await type("Sales 2");
    await enter();
    expect(sent).toEqual([
      [path, "Sales"],
      [path, "Sales 2"],
    ]);
    expect(form()).toBeNull();
  });
});
