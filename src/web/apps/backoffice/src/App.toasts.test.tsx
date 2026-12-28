// @vitest-environment jsdom
// Every toast of one open form speaks of that form, so App's toasts can replace its refusal with
// the success that followed (U158).
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { ModelMeta, ModuleMeta } from "./api.ts";
import { DataProvider } from "./data.tsx";
import { RecordPanel } from "./RecordPanel.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const note: ModelMeta = {
  name: "note",
  description: "",
  can_create: true,
  can_update: true,
  can_delete: false,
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
};
const modules: ModuleMeta[] = [{ id: "notes", name: "Notes", models: [note] }];

afterEach(() => vi.unstubAllGlobals());

it("says both the refusal and the success of one form about that form", async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => Response.json({ value: { id: "n1", rows: [], total: 0 } })),
  );
  const notify = vi.fn();
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  await act(async () =>
    root.render(
      <DataProvider
        token="t"
        modules={modules}
        apps={[]}
        notify={notify}
        confirm={async () => true}
        linkFor={() => null}
      >
        <RecordPanel
          model={note}
          fields={note.fields}
          row={null}
          defaults={{}}
          withheld={[]}
          title="Note"
          onClose={() => {}}
          onSaved={() => {}}
        />
      </DataProvider>,
    ),
  );
  const submit = () =>
    act(async () => host.querySelector<HTMLButtonElement>('button[type="submit"]')!.click());
  await submit();
  const input = host.querySelector<HTMLInputElement>("form input")!;
  await act(async () => {
    const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    set.call(input, "Milk");
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await submit();
  expect(notify.mock.calls.map((c) => c[1])).toEqual(["error", undefined]);
  const [refused, created] = notify.mock.calls.map((c) => c[2]?.about);
  expect(refused).toBeTruthy();
  expect(created).toBe(refused);
  await act(async () => root.unmount());
  host.remove();
});
