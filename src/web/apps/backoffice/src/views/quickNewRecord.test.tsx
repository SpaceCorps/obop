// @vitest-environment jsdom
// A record made from a picker of a board's quick form, or of the custom filter, with the real board,
// the real panel, the real picker and the real form of a new record. That form is drawn above the
// page, and its submit reaches the form around the picker through React: it saves the new record and
// nothing else. No card is added and no filter is set until the person asks for it.
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { FieldMeta, ModelMeta, ModuleMeta, Row } from "../api.ts";
import { DataProvider } from "../data.tsx";
import { FilterPanel } from "../FilterPanel.tsx";
import { emptyState, type ViewState } from "../query.ts";
import { KanbanView } from "./KanbanView.tsx";
import type { ViewProps } from "./types.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
// The board scrolls a column into view; jsdom has no layout to scroll.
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
const model = (name: string, fields: FieldMeta[], quick?: string[]): ModelMeta => ({
  name,
  description: "",
  can_create: true,
  can_update: true,
  can_delete: false,
  fields,
  actions: [],
  ui: quick ? { quick_create: quick } : { title: "{name}" },
});
const state = field("state", { kind: "select", required: true, options: ["new", "done"] });
const project = model("projects_project", [field("name", { required: true })]);
const party = model("party", [field("name", { required: true })]);
const projectOf = field("project_id", { kind: "ref", to: "projects_project" });
const task = model(
  "projects_task",
  [field("title", { required: true }), projectOf, state],
  ["title", "project_id"],
);
const order = model(
  "sale_order",
  [
    field("number", { computed: true }),
    field("party_id", { kind: "ref", to: "party", required: true }),
    state,
  ],
  ["party_id"],
);
const modules: ModuleMeta[] = [{ id: "m", name: "M", models: [project, party, task, order] }];

let tables: Record<string, Row[]>;
/** Every record sent to be made, in order. */
let sent: [string, Record<string, unknown>][];
/** Every set of filters the panel asked for. */
let filters: ViewState["facets"][];
let container: HTMLDivElement;
let root: Root;

const settle = async () => {
  for (let i = 0; i < 5; i++)
    await act(async () => {
      await new Promise((done) => setTimeout(done, 0));
    });
};
/** The form of a new record is loaded when it is first opened, which takes a while. */
const until = async (ready: () => boolean) => {
  for (let i = 0; i < 1500 && !ready(); i++)
    await act(async () => {
      await new Promise((done) => setTimeout(done, 20));
    });
  expect(ready()).toBe(true);
};

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  localStorage.clear();
  tables = {
    projects_project: [{ id: "old", name: "Alpha" }],
    party: [{ id: "old", name: "Alpha" }],
  };
  sent = [];
  filters = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      const [name, verb] = /\/api\/([\w/]+)/.exec(String(url))![1]!.split("/") as [string, string];
      const rows = (tables[name] ??= []);
      let value: unknown = { rows, total: rows.length };
      if (verb === "create") {
        const body = JSON.parse(String(init?.body)) as Record<string, unknown>;
        sent.push([name, body]);
        const row = { ...body, id: `${name}-${rows.length + 1}` } as Row;
        rows.push(row);
        value = row;
      }
      return new Response(JSON.stringify({ value }));
    }),
  );
  container = document.body.appendChild(document.createElement("div"));
  root = createRoot(container);
});
afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  document.body.replaceChildren();
  vi.unstubAllGlobals();
});

const show = async (screen: React.ReactNode) => {
  await act(async () =>
    root.render(
      <DataProvider
        token="t"
        modules={modules}
        apps={[]}
        notify={() => {}}
        confirm={async () => true}
        linkFor={() => null}
      >
        {screen}
      </DataProvider>,
    ),
  );
};

const setValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
async function type(input: HTMLInputElement, text: string) {
  await act(async () => input.focus());
  await act(async () => {
    setValue.call(input, text);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await settle();
}
const picker = () => container.querySelector<HTMLInputElement>('form [role="combobox"]')!;
const newForm = () => document.querySelector<HTMLFormElement>(".rp-stack form");

/** Open the list of the picker and choose the option with this text. */
async function choose(text: string) {
  await act(async () => {
    picker().focus();
    picker().click();
  });
  await settle();
  const option = [...document.querySelectorAll<HTMLElement>('[role="option"]')].find((o) =>
    o.textContent?.includes(text),
  )!;
  await act(async () => {
    option.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, cancelable: true }));
  });
  await settle();
}

/** The two ways to the form of a new record: with an empty search, and with a typed name. */
const ways = ["Create a new…", "Create and edit…"] as const;
type Way = (typeof ways)[number];

/** Make the record Gamma from the picker, and wait until its form is gone. */
async function makeGamma(way: Way) {
  if (way === "Create and edit…") {
    await type(picker(), "Gamma");
    await choose("Create and edit");
  } else await choose("Create a new");
  await until(() => !!newForm());
  if (way === "Create a new…")
    await type(newForm()!.querySelector<HTMLInputElement>('input[id$="-name"]')!, "Gamma");
  await act(async () =>
    document.querySelector<HTMLButtonElement>('.rp-stack button[type="submit"]')!.click(),
  );
  await until(() => !newForm());
  await settle();
}

const quick = () => container.querySelector<HTMLFormElement>("form.quick");
const title = () => quick()!.querySelector<HTMLInputElement>('input:not([role="combobox"])')!;
/** Press Add, as a click does: the focus leaves the picker first. */
async function add() {
  const button = container.querySelector<HTMLButtonElement>('form button[type="submit"]')!;
  await act(async () => button.focus());
  await settle();
  await act(async () => button.click());
  await settle();
}

/** Open the quick form of the column New on a board of `of`. */
async function openQuick(of: ModelMeta) {
  const props: ViewProps = {
    model: of,
    title: "Board",
    fields: of.fields,
    rows: [],
    state: { ...emptyState(), group: ["state"] },
    setState: () => {},
    selectedId: "",
    onOpen: () => {},
    canCreate: true,
    canUpdate: true,
    update: async () => null,
    create: async () => null,
    moveState: async () => null,
    total: 0,
    fetchAll: async () => ({ rows: [], total: 0, complete: true }) as never,
    canDelete: false,
    setDialog: () => {},
    newWith: () => {},
    drill: () => {},
  };
  await show(<KanbanView {...props} />);
  await act(async () =>
    container.querySelector<HTMLButtonElement>('button[aria-label="Add a card to New"]')!.click(),
  );
  await settle();
}

describe.each(ways)("a record made with “%s” from a board's quick form", (way) => {
  it.each([
    ["no project", false],
    ["another project chosen", true],
  ])(
    "adds no task with %s, and is the project of the task added next",
    async (_, chosen) => {
      await openQuick(task);
      await type(title(), "Paint");
      if (chosen) await choose("Alpha");
      await makeGamma(way);
      expect(sent).toEqual([["projects_project", { name: "Gamma" }]]);
      expect(title().value).toBe("Paint");
      expect(picker().value).toBe("Gamma");
      expect(quick()!.querySelector(".error")).toBeNull();
      await add();
      expect(sent.slice(1)).toEqual([
        ["projects_task", { title: "Paint", project_id: "projects_project-2", state: "new" }],
      ]);
    },
    60_000,
  );

  it.each([
    ["nothing chosen", false],
    ["another customer chosen", true],
  ])(
    "adds no order with %s, and is the customer of the order added next",
    async (_, chosen) => {
      await openQuick(order);
      if (chosen) await choose("Alpha");
      await makeGamma(way);
      expect(sent).toEqual([["party", { name: "Gamma" }]]);
      expect(quick()).not.toBeNull();
      expect(picker().value).toBe("Gamma");
      expect(quick()!.querySelector(".error")).toBeNull();
      await add();
      expect(sent.slice(1)).toEqual([["sale_order", { party_id: "party-2", state: "new" }]]);
    },
    60_000,
  );
});

function Panel() {
  const [at, setAt] = useState(emptyState());
  return (
    <FilterPanel
      model={task.name}
      meta={task}
      fields={[projectOf]}
      state={at}
      view="list"
      setState={(next) => {
        filters.push(next.facets);
        setAt(next);
      }}
      applyFavorite={() => {}}
    />
  );
}

describe.each(ways)("a record made with “%s” from the custom filter", (way) => {
  it.each([
    ["nothing chosen", false],
    ["another project chosen", true],
  ])(
    "sets no filter with %s, and is the one filtered by next",
    async (_, chosen) => {
      await show(<Panel />);
      await act(async () =>
        container.querySelector<HTMLButtonElement>(".fp-custom .linkbtn")!.click(),
      );
      await settle();
      if (chosen) await choose("Alpha");
      await makeGamma(way);
      expect(sent).toEqual([["projects_project", { name: "Gamma" }]]);
      expect(filters).toEqual([]);
      expect(picker().value).toBe("Gamma");
      await act(async () =>
        container.querySelector<HTMLButtonElement>('.fp-custom button[type="submit"]')!.click(),
      );
      expect(filters).toEqual([[{ op: "is", f: "project_id", v: ["projects_project-2"] }]]);
      expect(sent).toHaveLength(1);
    },
    60_000,
  );
});
