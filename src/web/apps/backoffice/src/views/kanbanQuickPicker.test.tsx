// @vitest-environment jsdom
// The quick form of a board column does not leave out a name that was typed into a picker and not
// picked: it picks the record the text names, else it adds no card and says so (U194).
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { FieldMeta, ModelMeta, ModuleMeta } from "../api.ts";
import { DataProvider } from "../data.tsx";
import { emptyState } from "../query.ts";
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
const model = (name: string, fields: FieldMeta[], quick: string[] = []): ModelMeta => ({
  name,
  description: "",
  can_create: true,
  can_update: true,
  can_delete: false,
  fields,
  actions: [],
  ui: { quick_create: quick },
});
const party = model("party", [field("name", { required: true })]);
const stage = field("stage", { kind: "select", required: true, options: ["new", "old"] });
const customer = field("customer_id", { kind: "ref", to: "party" });
const job = model("job", [field("title"), stage, customer], ["title", "customer_id"]);
/** A card of one reference, as a sales order's on its board. */
const order = model("order", [stage, customer], ["customer_id"]);
const modules: ModuleMeta[] = [{ id: "m", name: "M", models: [party, job, order] }];
const parties = [
  { id: "p1", name: "Nordlicht AB" },
  { id: "p2", name: "Nordhavn" },
];

let container: HTMLDivElement;
let root: Root;
let created: Record<string, unknown>[];

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  localStorage.clear();
  created = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      const command = /\/api\/([\w/]+)/.exec(String(url))![1]!;
      if (command.endsWith("/create")) created.push(JSON.parse(String(init?.body)));
      const rows = command.startsWith("party/") ? parties : [];
      return new Response(JSON.stringify({ value: { id: "n1", rows, total: rows.length } }));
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

const settle = async () => {
  for (let i = 0; i < 5; i++)
    await act(async () => {
      await new Promise((done) => setTimeout(done, 0));
    });
};

/** Open the quick form of the column New on a board of `of`. */
async function openForm(of: ModelMeta) {
  const rows = [{ id: "a", title: "x", stage: "new" }];
  const props: ViewProps = {
    model: of,
    title: "Board",
    fields: of.fields,
    rows,
    state: { ...emptyState(), group: ["stage"] },
    setState: () => {},
    selectedId: "",
    onOpen: () => {},
    canCreate: true,
    canUpdate: true,
    update: async () => null,
    create: async () => null,
    moveState: async () => null,
    total: rows.length,
    fetchAll: async () => ({ rows: [], total: 0, complete: true }) as never,
    canDelete: false,
    setDialog: () => {},
    newWith: () => {},
    drill: () => {},
  };
  await act(async () => {
    root.render(
      <DataProvider
        token="t"
        modules={modules}
        apps={[]}
        notify={() => {}}
        confirm={async () => true}
        linkFor={() => null}
      >
        <KanbanView {...props} />
      </DataProvider>,
    );
  });
  await act(async () =>
    container.querySelector<HTMLButtonElement>('button[aria-label="Add a card to New"]')!.click(),
  );
  await settle();
}

const form = () => container.querySelector<HTMLFormElement>("form.quick");
const picker = () => form()!.querySelector<HTMLInputElement>('[role="combobox"]')!;
const setValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
async function type(input: HTMLInputElement, text: string) {
  await act(async () => input.focus());
  await act(async () => {
    setValue.call(input, text);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await settle();
}
/** Press Add, as a click does: the focus leaves the picker first. */
async function add() {
  const button = form()!.querySelector<HTMLButtonElement>('button[type="submit"]')!;
  await act(async () => button.focus());
  await settle();
  await act(async () => button.click());
  await settle();
}

describe("a board's quick form with a picker", () => {
  it("adds no card while the typed name is not picked, and says so", async () => {
    await openForm(job);
    await type(form()!.querySelector<HTMLInputElement>('input:not([role="combobox"])')!, "Taxi");
    await type(picker(), "Nord");
    await add();
    expect(created).toEqual([]);
    expect(form()!.textContent).toContain("“Nord” is not chosen yet");
    expect(picker().value).toBe("Nord");
  });

  it("stays open for a card of the reference alone", async () => {
    await openForm(order);
    await type(picker(), "Nord");
    await add();
    expect(created).toEqual([]);
    expect(form()?.textContent).toContain("“Nord” is not chosen yet");
  });

  it("takes the message back with the name, when the name is dropped with Escape", async () => {
    await openForm(order);
    await type(picker(), "Nord");
    await add();
    expect(form()?.textContent).toContain("“Nord” is not chosen yet");
    await act(async () => picker().focus());
    await settle();
    await act(async () => {
      picker().dispatchEvent(
        new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }),
      );
    });
    await settle();
    expect(picker().value).toBe("");
    expect(form()?.textContent).not.toContain("not chosen yet");
    expect(picker().getAttribute("aria-invalid")).toBeNull();
  });

  it("picks the record the typed text names and adds the card with it", async () => {
    await openForm(job);
    await type(picker(), "nordhavn");
    await add();
    expect(created).toEqual([{ stage: "new", customer_id: "p2" }]);
  });
});
