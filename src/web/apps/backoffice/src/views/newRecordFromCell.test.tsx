// @vitest-environment jsdom
// The real list page with its cells, its filter panel, its picker and the form of a new record. That
// form is drawn at the end of the page: it must not count as a place outside the cell or the panel
// it was opened from. And a cell is saved once, whose late answer does not end the next cell.
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { FieldMeta, ModelMeta, ModuleMeta, Row } from "../api.ts";
import type { App } from "../Chrome.tsx";
import { DataProvider } from "../data.tsx";
import { ModelPage } from "../ModelPage.tsx";
import type { Route } from "../route.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
Element.prototype.scrollIntoView ??= () => {};

const field = (name: string, extra: Partial<FieldMeta> = {}): FieldMeta => ({
  name,
  kind: "text",
  description: "",
  class: "none",
  personal_data: false,
  required: false,
  ...extra,
});
const model = (name: string, title: string, fields: FieldMeta[]): ModelMeta => ({
  name,
  description: "",
  can_create: true,
  can_update: true,
  can_delete: false,
  fields: [field(title, { required: true }), ...fields],
  actions: [],
  ui: { title: `{${title}}` },
});
const party = model("party", "name", []);
const project = model("projects_project", "name", [field("lead_id", { kind: "ref", to: "party" })]);
const task = model("projects_task", "title", [
  field("project_id", { kind: "ref", to: "projects_project" }),
  field("note"),
  field("place"),
]);
const module: ModuleMeta = { id: "projects", name: "Projects", models: [task, project, party] };
const app = { id: "projects", name: "Projects", color: "#000000", module } as unknown as App;
const start: Route = {
  app: "projects",
  model: "projects_task",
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

let tables: Record<string, Row[]>;
/** Every record sent to be made or changed, in order. */
let sent: [string, Record<string, unknown>][];
/** Set: the answers to a change wait here until they are let go. */
let held: (() => void)[] | null;
let refuse: string;
let at: Route;
let container: HTMLDivElement;
let root: Root;

const wait = (ms: number) => act(async () => new Promise<void>((done) => setTimeout(done, ms)));
const settle = async () => {
  for (let i = 0; i < 5; i++) await wait(0);
};
/** The form of a new record is loaded when it is first opened, which takes a while. */
const until = async (ready: () => boolean) => {
  for (let i = 0; i < 1500 && !ready(); i++) await wait(20);
  expect(ready()).toBe(true);
};

function Page() {
  const [route, setRoute] = useState(start);
  at = route;
  return (
    <ModelPage app={app} model={task} route={route} go={(r) => setRoute({ ...start, ...r })} />
  );
}

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  localStorage.clear();
  localStorage.setItem("obop-list-edit:projects_task", "true");
  tables = {
    party: [],
    projects_project: [
      { id: "a", name: "Alpha" },
      { id: "b", name: "Beta" },
    ],
    projects_task: [
      { id: "t1", title: "Paint", project_id: "a", note: "one", place: "here" },
      { id: "t2", title: "Sweep", project_id: "b", note: "two", place: "there" },
    ],
  };
  sent = [];
  held = null;
  refuse = "";
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      const [name, verb] = /\/api\/([\w/]+)/.exec(String(url))![1]!.split("/") as [string, string];
      const rows = (tables[name] ??= []);
      if (verb !== "create" && verb !== "update")
        return Response.json({ value: { rows, total: rows.length }, denied: [] });
      const body = JSON.parse(String(init?.body)) as Record<string, unknown>;
      sent.push([`${name}.${verb}`, body]);
      const error = refuse;
      if (held && verb === "update") await new Promise<void>((go) => held!.push(go));
      if (error) return Response.json({ error }, { status: 400 });
      const old = rows.find((r) => r.id === body.id);
      const row = { id: "new", ...old, ...body } as Row;
      tables[name] = old ? rows.map((r) => (r === old ? row : r)) : [...rows, row];
      return Response.json({ value: row, denied: [] });
    }),
  );
  container = document.body.appendChild(document.createElement("div"));
  root = createRoot(container);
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
  await until(() => !!cell(0, "project_id")?.textContent?.includes("Alpha"));
});
afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  document.body.replaceChildren();
  vi.unstubAllGlobals();
});

const names = ["title", "project_id", "note", "place"];
const cell = (r: number, name: string) =>
  container.querySelector<HTMLElement>(`td[data-r="${r}"][data-c="${names.indexOf(name) + 1}"]`)!;
const editing = () => container.querySelector<HTMLElement>("td.editing");
const box = () => editing()!.querySelector<HTMLInputElement>("input")!;
const form = () => [...document.querySelectorAll<HTMLElement>(".rp-stack")].at(-1);
const nameBox = () => form()!.querySelector<HTMLInputElement>('input[id$="-name"]')!;
const panel = () => container.querySelector<HTMLElement>(".fp-wrap");
const picker = () => panel()!.querySelector<HTMLInputElement>('[role="combobox"]')!;

/** A press with the mouse: it goes down, the focus moves to what can hold it, and it is a click. */
async function press(el: HTMLElement) {
  const takes = el.closest<HTMLElement>("input, button, select, [tabindex]");
  await act(async () => {
    if (!el.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, cancelable: true }))) return;
    if (takes) takes.focus();
    else (document.activeElement as HTMLElement).blur();
  });
  await act(async () => el.click());
  await settle();
}
const key = async (k: string, times = 1) => {
  for (let i = 0; i < times; i++)
    await act(async () => {
      document.activeElement!.dispatchEvent(
        new KeyboardEvent("keydown", { key: k, bubbles: true, cancelable: true }),
      );
    });
  await settle();
};
const setValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
async function type(input: HTMLInputElement, text: string) {
  await act(async () => {
    setValue.call(input, text);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await settle();
}
const option = (text: string) =>
  [...document.querySelectorAll<HTMLElement>('[role="option"]')].find((o) =>
    o.textContent?.includes(text),
  )!;
const answer = async () => {
  const waiting = held!;
  held = null;
  await act(async () => waiting.forEach((go) => go()));
  await settle();
};

/** The two ways to the form of a new record: with an empty search, and with a typed name. */
const ways = ["Create a new…", "Create and edit…"] as const;
type Way = (typeof ways)[number];
async function openForm(from: HTMLInputElement, way: Way) {
  if (way === "Create and edit…") await type(from, "Gamma");
  await press(option(way.slice(0, -1)));
  await until(() => !form() || !!nameBox());
  expect(form()).toBeDefined();
  await settle();
}
/** Press in the form, name the record Gamma and create it. */
async function createGamma() {
  await press(nameBox());
  expect(form()).toBeDefined();
  await type(nameBox(), "Gamma");
  await press(form()!.querySelector<HTMLButtonElement>('button[type="submit"]')!);
  await until(() => !form());
  await settle();
}

describe.each(ways)("“%s” in a cell of the list", (way) => {
  it("opens a form that stays, and the new record is saved in the cell once", async () => {
    await press(cell(0, "project_id"));
    await openForm(box(), way);
    expect(editing()).toBe(cell(0, "project_id"));
    await createGamma();
    expect(sent).toEqual([
      ["projects_project.create", { name: "Gamma" }],
      ["projects_task.update", { id: "t1", project_id: "new" }],
    ]);
    expect(editing()).toBeNull();
    expect(cell(0, "project_id").textContent).toContain("Gamma");
  }, 60_000);

  it("sends nothing when the form is closed, and the cell closes with the next Escape", async () => {
    await press(cell(0, "project_id"));
    await openForm(box(), way);
    await key("Escape");
    expect(form()).toBeUndefined();
    expect(editing()).toBe(cell(0, "project_id"));
    expect(box().value).toBe("Alpha");
    await key("Escape");
    expect(editing()).toBeNull();
    expect(sent).toEqual([]);
    expect(cell(0, "project_id").textContent).toContain("Alpha");
  }, 60_000);
});

it("a choice made before the form was opened is not saved by closing the form", async () => {
  await press(cell(0, "project_id"));
  await press(option("Beta"));
  await press(box());
  await openForm(box(), "Create a new…");
  await key("Escape");
  expect(sent).toEqual([]);
  expect(box().value).toBe("Beta");
  await press(document.body);
  expect(sent).toEqual([["projects_task.update", { id: "t1", project_id: "b" }]]);
  expect(editing()).toBeNull();
}, 60_000);

describe("a cell that is being saved", () => {
  beforeEach(async () => {
    await press(cell(0, "note"));
    await type(box(), "changed");
    held = [];
  });
  const change = ["projects_task.update", { id: "t1", note: "changed" }];

  it.each([
    ["Enter", null],
    ["Tab", "place"],
  ])("is sent once when %s is pressed three times", async (k, next) => {
    await key(k, 3);
    expect(sent).toEqual([change]);
    await answer();
    expect(sent).toEqual([change]);
    expect(editing()).toBe(next && cell(0, next));
  });

  it("is sent once when Enter comes twice before the page is drawn again", async () => {
    await act(async () => {
      for (let i = 0; i < 2; i++)
        box().dispatchEvent(
          new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }),
        );
    });
    expect(sent).toEqual([change]);
  });

  it.each([
    ["Enter", "Enter"],
    ["Tab", "Tab"],
    ["a press on the next cell", null],
    ["Enter and Escape", "Escape"],
  ])("leaves the next cell open when the answer comes late, after %s", async (_, k) => {
    if (k === "Escape") await key("Enter");
    if (k) await key(k);
    await press(cell(1, "note"));
    await type(box(), "half typ");
    await answer();
    expect(editing()).toBe(cell(1, "note"));
    expect(box().value).toBe("half typ");
    expect(sent).toEqual([change]);
    expect(cell(0, "note").textContent).toContain("changed");
  });

  it("can be sent again after a refusal", async () => {
    refuse = "The period is closed";
    await key("Enter");
    await answer();
    expect(editing()!.querySelector('[role="alert"]')).not.toBeNull();
    refuse = "";
    await key("Enter");
    expect(sent).toEqual([change, change]);
    expect(editing()).toBeNull();
  });
});

describe("the filter panel", () => {
  beforeEach(async () => {
    await press(container.querySelector<HTMLElement>("button.caretbtn")!);
    await press(panel()!.querySelector<HTMLElement>(".fp-custom .linkbtn")!);
    const select = panel()!.querySelector<HTMLSelectElement>(".fp-custom select")!;
    await act(async () => {
      select.value = "project_id";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await press(picker());
  });

  it.each(ways)(
    "stays open for a press in the form of “%s”, and filters by the new record once added",
    async (way) => {
      await openForm(picker(), way);
      await createGamma();
      expect(panel()).not.toBeNull();
      expect(picker().value).toBe("Gamma");
      expect(at.st).toBe("");
      expect(sent).toEqual([["projects_project.create", { name: "Gamma" }]]);
      await press(panel()!.querySelector<HTMLElement>('.fp-custom button[type="submit"]')!);
      expect(at.st).toContain('"v":["new"]');
    },
    60_000,
  );

  it("closes after the form with Escape, and the form after a list open in it", async () => {
    await openForm(picker(), "Create a new…");
    const lead = form()!.querySelector<HTMLInputElement>('[role="combobox"]')!;
    await press(lead);
    expect(lead.getAttribute("aria-expanded")).toBe("true");
    await key("Escape");
    expect(lead.getAttribute("aria-expanded")).toBe("false");
    expect(form()).toBeDefined();
    await key("Escape");
    expect(form()).toBeUndefined();
    expect(panel()).not.toBeNull();
    await key("Escape");
    expect(panel()).toBeNull();
  }, 60_000);

  it("stays open when a press beside the form closes the form, and closes with the next", async () => {
    await openForm(picker(), "Create a new…");
    await press(document.querySelector<HTMLElement>(".overlay")!);
    expect(form()).toBeUndefined();
    expect(panel()).not.toBeNull();
    await press(document.body);
    expect(panel()).toBeNull();
  }, 60_000);

  it("closes for a press elsewhere on the page", async () => {
    await press(cell(0, "title"));
    expect(panel()).toBeNull();
  });
});
