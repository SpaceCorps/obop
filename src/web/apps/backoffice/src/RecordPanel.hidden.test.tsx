// @vitest-environment jsdom
// A field the package keeps out of forms (`ui.hidden`, docs/MODULES.md) is not drawn in the
// record's form, like in the lists and the line forms (U012: the till's switches nothing reads).
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { FieldMeta, ModelMeta, ModuleMeta, Row } from "./api.ts";
import { DataProvider } from "./data.tsx";
import { RecordPanel } from "./RecordPanel.tsx";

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
const till: ModelMeta = {
  name: "till",
  description: "",
  can_create: true,
  can_update: true,
  can_delete: false,
  fields: [
    field("name", { required: true }),
    field("allow_refunds", { kind: "bool", ui: { hidden: true } }),
    field("active", { kind: "bool" }),
  ],
  actions: [],
};
const modules: ModuleMeta[] = [{ id: "pos", name: "Point of Sale", models: [till] }];

let container: HTMLDivElement;
let root: Root;

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string) =>
      String(url).includes("/till/update")
        ? new Response(JSON.stringify({ error: "till.allow_refunds must be a yes or a no" }), {
            status: 400,
          })
        : new Response(JSON.stringify({ value: { id: "t1", rows: [], total: 0 } })),
    ),
  );
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
  // jsdom has no scrollTo: the panel scrolls to its banner.
  HTMLElement.prototype.scrollTo = () => {};
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
});

async function open(row: Row | null) {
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
        <RecordPanel
          key={row?.id ?? "new"}
          model={till}
          fields={till.fields}
          row={row}
          defaults={{}}
          withheld={[]}
          title="Till"
          onClose={() => {}}
          onSaved={() => {}}
        />
      </DataProvider>,
    );
  });
}

const form = () => container.querySelector("form")!;

describe("a field kept out of forms", () => {
  it("is not drawn for a new or a saved record", async () => {
    await open(null);
    expect(form().textContent).toContain("Active");
    expect(form().textContent).not.toContain("Allow refunds");
    await open({ id: "t1", name: "Front", allow_refunds: true, active: true });
    expect(form().textContent).toContain("Active");
    expect(form().textContent).not.toContain("Allow refunds");
  });

  it("is not where a refusal that names it is shown: the form says it", async () => {
    await open({ id: "t1", name: "Front", active: true });
    await act(async () => {
      const box = form().querySelector<HTMLInputElement>("input[type=checkbox]")!;
      box.click();
    });
    await act(async () => {
      container.querySelector<HTMLButtonElement>('button[type="submit"]')!.click();
    });
    // The banner of the form, not the line under a field that is not there.
    expect(container.querySelector(".error.banner")?.textContent).toContain(
      "must be a yes or a no",
    );
  });
});
