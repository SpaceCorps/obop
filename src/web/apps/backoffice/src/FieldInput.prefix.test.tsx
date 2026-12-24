// @vitest-environment jsdom
// The name of a field inside its control (`InputProps.prefix`): which kinds get the box, and that
// FormBody hides the label above only for those.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { FieldMeta, ModelMeta, ModuleMeta } from "./api.ts";
import { DataProvider } from "./data.tsx";
import { FieldFormProvider } from "./inputs/form.ts";
import { FieldInput, PREFIXED_KINDS } from "./fields.tsx";
import { FormBody } from "./FormBody.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const field = (
  name: string,
  kind: FieldMeta["kind"],
  extra: Partial<FieldMeta> = {},
): FieldMeta => ({
  name,
  kind,
  description: "",
  class: "none",
  personal_data: false,
  required: false,
  ...extra,
});
const people: ModelMeta = {
  name: "person",
  description: "",
  can_create: true,
  can_update: true,
  can_delete: false,
  fields: [field("name", "text")],
  actions: [],
};
const modules: ModuleMeta[] = [{ id: "m", name: "M", models: [people] }];

let container: HTMLDivElement;
let root: Root;
beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => new Response(JSON.stringify({ value: { rows: [], total: 0 } }))),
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

const wrap = (el: React.ReactElement) => (
  <DataProvider
    token="t"
    modules={modules}
    apps={[]}
    notify={() => {}}
    confirm={async () => true}
    linkFor={() => null}
  >
    {el}
  </DataProvider>
);
const render = async (el: React.ReactElement) => {
  await act(async () => root.render(wrap(el)));
};
const boxes = () => container.querySelectorAll(".control-wrap.has-prefix");

const fields: Record<string, FieldMeta> = {
  select: field("f", "select", { options: ["a", "b"] }),
  ref: field("f", "ref", { to: "person" }),
  date: field("f", "date"),
  datetime: field("f", "datetime"),
  number: field("f", "number"),
  decimal: field("f", "decimal", { precision: 10, scale: 2 }),
  money: field("f", "money"),
  text: field("f", "text"),
};
const prefix = { text: "Thing" };
const input = (f: FieldMeta, extra: Partial<React.ComponentProps<typeof FieldInput>> = {}) => (
  <FieldInput field={f} value="" onChange={() => {}} id="x" prefix={prefix} {...extra} />
);

describe("FieldInput with a prefix", () => {
  it.each(Object.keys(fields))("draws exactly one box for %s", async (kind) => {
    await render(input(fields[kind]!));
    expect(boxes().length).toBe(1);
    expect(container.querySelectorAll(".field-prefix").length).toBe(1);
    expect(container.querySelector(".field-prefix-text")?.textContent).toBe("Thing");
  });

  it.each(Object.keys(fields))("draws none for %s when compact", async (kind) => {
    await render(input(fields[kind]!, { compact: true }));
    expect(boxes().length).toBe(0);
  });

  it.each(Object.keys(fields))("draws none for %s with no prefix", async (kind) => {
    await render(input(fields[kind]!, { prefix: undefined }));
    expect(boxes().length).toBe(0);
  });

  it.each(["longtext", "bool", "file", "image"] as const)(
    "never draws a box for %s",
    async (kind) => {
      expect(PREFIXED_KINDS.has(kind)).toBe(false);
      await render(
        <FieldFormProvider value={{ model: people, peek: () => undefined, fill: () => {} }}>
          {input(field("f", kind))}
        </FieldFormProvider>,
      );
      expect(boxes().length).toBe(0);
    },
  );

  it("keeps a text field's counter outside the box", async () => {
    await render(input(field("f", "text", { max_length: 20 }), { value: "x".repeat(19) }));
    expect(boxes().length).toBe(1);
    const counter = container.querySelector(".counter");
    expect(counter).not.toBeNull();
    expect(container.querySelector(".control-wrap")!.contains(counter)).toBe(false);
  });
});

describe("FormBody hides the label above only for the boxed kinds", () => {
  const model: ModelMeta = {
    ...people,
    name: "thing",
    fields: [
      field("status", "select", { options: ["a", "b"], required: true }),
      field("title", "text"),
      field("notes", "longtext"),
      field("done", "bool"),
      field("locked", "select", { options: ["a", "b"] }),
      field("secret", "select", { options: ["a", "b"] }),
    ],
  };
  const body = (governed: string[], masked: string[]) => (
    <FormBody
      model={model}
      fields={model.fields}
      row={{
        id: "r1",
        status: "a",
        title: "T",
        notes: "",
        done: false,
        locked: "a",
        secret: "***",
      }}
      title="Thing"
      canEdit
      phone={false}
      busy={false}
      dirty={false}
      statusField={undefined}
      currency={undefined}
      withheld={[]}
      error={null}
      invalid={{}}
      refused={{}}
      value={(f) =>
        ({ status: "a", title: "T", notes: "", done: false, locked: "a", secret: "***" })[
          f.name
        ] as never
      }
      masked={(f) => masked.includes(f.name)}
      changed={() => false}
      governed={(f) => governed.includes(f.name)}
      sections={[{ key: "s", label: "", fields: model.fields, collapsed: false, personal: false }]}
      fixed={() => false}
      editable
      onEdit={() => {}}
      clearField={() => {}}
      onMove={() => {}}
      onSubmit={() => {}}
      onDiscard={() => {}}
      save={async () => null}
    />
  );
  const labelOf = (name: string) =>
    container.querySelector<HTMLLabelElement>(`label[for="f-thing-${name}"]`)!;

  it("hides it for a select and shows it for a long text and a checkbox", async () => {
    await render(body([], []));
    expect(labelOf("status").classList.contains("sr-only")).toBe(true);
    expect(labelOf("title").classList.contains("sr-only")).toBe(true);
    expect(labelOf("notes").classList.contains("sr-only")).toBe(false);
    expect(labelOf("done").classList.contains("sr-only")).toBe(false);
    expect(container.querySelector(".field-prefix-text")?.textContent).toBe("Status");
  });

  it("keeps the label above for a governed and a masked field", async () => {
    await render(body(["locked"], ["secret"]));
    expect(labelOf("locked").classList.contains("sr-only")).toBe(false);
    expect(labelOf("secret").classList.contains("sr-only")).toBe(false);
    expect(labelOf("status").classList.contains("sr-only")).toBe(true);
  });
});
