// @vitest-environment jsdom
// The real list page with its cells, its filter panel, its picker and the form of a new record. That
// form is drawn at the end of the page: it must not count as a place outside the cell or the panel
// it was opened from. And a cell is saved once, whose late answer does not end the next cell, nor is
// it left open for a row that went away meanwhile.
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
const milestone = model("projects_milestone", "name", [
  field("project_id", { kind: "ref", to: "projects_project" }),
]);
const project: ModelMeta = {
  ...model("projects_project", "name", [field("lead_id", { kind: "ref", to: "party" })]),
  children: [{ model: "projects_milestone", via: "project_id", shape: "lines" }],
};
const task = model("projects_task", "title", [
  field("project_id", { kind: "ref", to: "projects_project" }),
  field("note"),
  field("place"),
  field("level", { kind: "select", options: ["low", "high"] }),
]);
const module: ModuleMeta = {
  id: "projects",
  name: "Projects",
  models: [task, project, milestone, party],
};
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
let goTo: (route: Partial<Route>) => Promise<void>;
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
  goTo = async (r) => {
    await act(async () => setRoute({ ...route, ...r }));
    await settle();
  };
  return (
    <ModelPage app={app} model={task} route={route} go={(r) => setRoute({ ...start, ...r })} />
  );
}

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  localStorage.clear();
  localStorage.setItem("obop-list-edit:projects_task", "true");
  localStorage.setItem("obop-pagesize", "25");
  tables = {
    party: [],
    projects_project: [
      { id: "a", name: "Alpha" },
      { id: "b", name: "Beta" },
    ],
    projects_task: [
      { id: "t1", title: "Paint", project_id: "a", note: "one", place: "here", level: "low" },
      { id: "t2", title: "Sweep", project_id: "b", note: "two", place: "there", level: "low" },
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
      const body = JSON.parse(String(init?.body)) as Record<string, unknown>;
      if (verb === "get")
        return Response.json({ value: rows.find((r) => r.id === body.id), denied: [] });
      if (verb !== "create" && verb !== "update")
        return Response.json({ value: { rows, total: rows.length }, denied: [] });
      sent.push([`${name}.${verb}`, body]);
      const error = refuse;
      if (held && verb === "update") await new Promise<void>((go) => held!.push(go));
      if (error) return Response.json({ error }, { status: 400 });
      const old = rows.find((r) => r.id === body.id);
      const row = { id: "made", ...old, ...body } as Row;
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
        linkFor={(name, q) => `#/${name}/${q?.id}`}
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

const cell = (r: number, name: string) =>
  container.querySelector<HTMLElement>(`td[data-r="${r}"][data-f="${name}"]`)!;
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
const key = async (k: string, times = 1, shiftKey = false) => {
  for (let i = 0; i < times; i++)
    await act(async () => {
      document.activeElement!.dispatchEvent(
        new KeyboardEvent("keydown", { key: k, shiftKey, bubbles: true, cancelable: true }),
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
      ["projects_task.update", { id: "t1", project_id: "made" }],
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

it("“Add a line” in the form keeps it open, and closing it saves the new record once", async () => {
  // The first form of a page is loaded while it opens; from the second on it is there at once.
  await press(cell(0, "project_id"));
  await openForm(box(), "Create a new…");
  await key("Escape");
  await openForm(box(), "Create and edit…");
  const add = [...form()!.querySelectorAll("button")].find((b) => b.textContent === "Add a line")!;
  await press(add);
  await settle();
  const created = ["projects_project.create", { name: "Gamma" }];
  expect(sent).toEqual([created]);
  expect(form()).toBeDefined();
  expect(editing()).toBe(cell(0, "project_id"));
  for (let i = 0; i < 4 && document.querySelector('[role="dialog"]'); i++) await key("Escape");
  expect(form()).toBeUndefined();
  expect(sent).toEqual([created, ["projects_task.update", { id: "t1", project_id: "made" }]]);
  expect(editing()).toBeNull();
}, 60_000);

it("a middle click in the form or in an open cell does not open the row in a new tab", async () => {
  const open = vi.spyOn(window, "open").mockReturnValue(null);
  const middle = (el: HTMLElement) =>
    act(async () => el.dispatchEvent(new MouseEvent("auxclick", { button: 1, bubbles: true })));
  await press(cell(0, "project_id"));
  await openForm(box(), "Create a new…");
  await middle(nameBox());
  await key("Escape");
  await middle(box());
  expect(open).not.toHaveBeenCalled();
  await middle(cell(1, "note"));
  expect(open).toHaveBeenCalledExactlyOnceWith("#/projects_task/t2", "_blank", "noopener");
  open.mockRestore();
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

  it.each([
    ["Tab after Enter", ["Enter", "Tab"], "place"],
    ["Shift+Tab after Enter", ["Enter", "Shift+Tab"], "project_id"],
    ["the last of Tab and Shift+Tab", ["Tab", "Shift+Tab"], "project_id"],
    ["Tab, also when Enter follows", ["Tab", "Enter"], "place"],
  ])("goes on with %s once it is saved, and is sent once", async (_, keys, next) => {
    for (const k of keys) await key(k.replace("Shift+", ""), 1, k.startsWith("Shift+"));
    expect(editing()).toBe(cell(0, "note"));
    await answer();
    expect(sent).toEqual([change]);
    expect(editing()).toBe(cell(0, next));
  });

  it("does not go on with a Tab when it was left meanwhile, or refused", async () => {
    await key("Enter");
    await key("Tab");
    await press(container.querySelector<HTMLElement>('[role="search"] [role="combobox"]')!);
    await answer();
    expect(editing()).toBeNull();
    refuse = "The period is closed";
    held = [];
    await press(cell(1, "note"));
    await type(box(), "changed");
    await key("Enter");
    await key("Tab");
    await answer();
    expect(editing()).toBe(cell(1, "note"));
    refuse = "";
    await key("Enter");
    expect(editing()).toBeNull();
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

it("a choice keeps the focus while it is saved, so that Tab is heard", async () => {
  await press(cell(0, "level"));
  held = [];
  const select = editing()!.querySelector("select")!;
  const choose = (value: string) =>
    act(async () => {
      select.value = value;
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
  await choose("high");
  // A browser takes the focus from a disabled one.
  expect(select.disabled).toBe(false);
  await choose("low");
  expect(select.value).toBe("high");
  await key("Tab", 1, true);
  await answer();
  expect(sent).toEqual([["projects_task.update", { id: "t1", level: "high" }]]);
  expect(editing()).toBe(cell(0, "place"));
});

describe("a row that leaves the list while its cell is saved", () => {
  const search = (text: string) =>
    type(container.querySelector<HTMLInputElement>('[role="search"] [role="combobox"]')!, text);
  const narrowed = async (text: string) => {
    await search(text);
    await wait(300);
  };
  const change = ["projects_task.update", { id: "t1", place: "gone" }];
  const shown = () => container.querySelector("tbody")?.textContent?.includes("Paint") ?? false;

  it.each(["Enter", "Tab", "Shift+Tab"])(
    "ends its cell after %s, and the keys go on",
    async (k) => {
      await narrowed("here");
      await press(cell(0, "place"));
      await type(box(), "gone");
      await key(k.replace("Shift+", ""), 1, k.startsWith("Shift+"));
      expect(shown()).toBe(false);
      // The row below took its place, and the focus with it.
      expect(document.activeElement).toBe(cell(0, "place"));
      await key("ArrowLeft");
      await key("F2");
      expect(editing()).toBe(cell(0, "note"));
      await key("Escape");
      await narrowed("");
      expect(shown()).toBe(true);
      expect(editing()).toBeNull();
      await press(document.body);
      expect(sent).toEqual([change]);
      expect(cell(0, "place").textContent).toContain("gone");
    },
  );

  // With a search text the page itself sorts the records and cuts them into pages.
  const sorted = (dir: string) =>
    `{"s":{"f":"title","dir":"${dir}"},"q":[{"op":"search","v":"t"}]}`;
  const byProject = '{"g":["project_id"]}';
  const closeGroup = () => press(container.querySelector<HTMLElement>(".gbtn")!);
  const column = async () => {
    const list = () => document.querySelectorAll<HTMLInputElement>(".colmenu label");
    if (!list().length)
      await press(container.querySelector<HTMLElement>('[aria-label^="Choose columns"]')!);
    const place = [...list()].find((l) => /place/i.test(l.textContent!))!;
    await press(place.querySelector("input")!);
  };
  const again = async () => {
    const later = Date.now() + 60_000 * ++minutes;
    const now = vi.spyOn(Date, "now").mockReturnValue(later);
    await act(async () => dispatchEvent(new Event("focus")));
    now.mockRestore();
    await settle();
  };
  let minutes = 0;
  let deleted: Row;
  const ways: [string, () => Promise<void>, () => Promise<void>, string?][] = [
    ["another search", () => narrowed("Sweep"), () => narrowed("t"), sorted("asc")],
    ["another page", () => goTo({ page: "2" }), () => goTo({ page: "1" }), sorted("asc")],
    [
      "another sort",
      () => goTo({ st: sorted("desc") }),
      () => goTo({ st: sorted("asc") }),
      sorted("asc"),
    ],
    ["a closed group", closeGroup, closeGroup, byProject],
    ["another view", () => goTo({ view: "kanban" }), () => goTo({ view: "list" })],
    ["a hidden column", column, column],
    [
      "a deletion by someone else",
      async () => {
        deleted = tables.projects_task!.find((r) => r.id === "t1")!;
        tables.projects_task = tables.projects_task!.filter((r) => r !== deleted);
        await again();
      },
      async () => {
        tables.projects_task = [deleted, ...tables.projects_task!.filter((r) => r.id !== "t1")];
        await again();
      },
    ],
  ];
  describe.each(ways)("by %s", (_, away, back, st) => {
    it.each(["", "The period is closed"])("does not open it again (refused: “%s”)", async (no) => {
      if (st) {
        for (let i = 0; i < 30; i++)
          tables.projects_task!.push({ id: `z${i}`, title: `Zest ${i}`, project_id: "b" });
        await again();
        await goTo({ st });
      }
      const td = () => container.querySelector<HTMLElement>('td[data-f="place"]')!;
      await press(td());
      await type(box(), "gone");
      held = [];
      refuse = no;
      await key("Enter");
      await away();
      expect(editing()).toBeNull();
      await answer();
      refuse = "";
      await back();
      expect(shown()).toBe(true);
      expect(td()).not.toBeNull();
      expect(editing()).toBeNull();
      await press(document.body);
      expect(sent).toEqual([change]);
    });
  });

  it("leaves the same cell open when it was opened again before the answer", async () => {
    await narrowed("t");
    await press(cell(0, "place"));
    await type(box(), "gone");
    held = [];
    await key("Enter");
    await narrowed("Sweep");
    await narrowed("t");
    await press(cell(0, "place"));
    await type(box(), "half typ");
    await answer();
    expect(editing()).toBe(cell(0, "place"));
    expect(box().value).toBe("half typ");
    expect(sent).toEqual([change]);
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
      expect(at.st).toContain('"v":["made"]');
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
