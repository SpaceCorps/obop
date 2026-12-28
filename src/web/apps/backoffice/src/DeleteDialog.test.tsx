// @vitest-environment jsdom
// The delete question says each thing once, and speaks to the person asked (U113, U236).
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import { BulkDialog } from "./BulkDialog.tsx";
import type { ModelMeta } from "./api.ts";
import { DataProvider } from "./data.tsx";
import { DeleteDialog } from "./DeleteDialog.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const lead: ModelMeta = {
  name: "lead",
  description: "",
  can_create: true,
  can_update: true,
  can_delete: true,
  fields: [],
  actions: [],
};

async function asked(labels: string[]) {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  await act(async () =>
    root.render(
      <DataProvider
        token="t"
        modules={[]}
        apps={[]}
        notify={() => {}}
        confirm={async () => true}
        linkFor={() => null}
      >
        <DeleteDialog
          model={lead}
          noun="lead"
          records={labels.map((label, i) => ({ id: String(i), label }))}
          onClose={() => {}}
          onDone={() => {}}
        />
      </DataProvider>,
    ),
  );
  const dialog = document.body.querySelector('[role="alertdialog"]')!;
  const title = dialog.querySelector("h2")!.textContent;
  const lines = [...dialog.querySelectorAll("p")].map((p) => p.textContent);
  act(() => root.unmount());
  document.body.replaceChildren();
  return [title, ...lines];
}

it("asks once about one record", async () => {
  expect(await asked(["Annual support renewal"])).toEqual([
    "Delete lead “Annual support renewal”?",
    "This cannot be undone.",
  ]);
});

it("says of several records that the used ones are kept, and nothing about agents", async () => {
  expect(await asked(["One", "Two"])).toEqual([
    "Delete 2 leads?",
    "This cannot be undone.",
    "Records that others still use are kept, and you will see which ones.",
  ]);
});

/** The confirm step of a bulk act over every record a search matches. */
async function askedOfAll(deletes: boolean) {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  await act(async () =>
    root.render(
      <BulkDialog
        title={deletes ? "Delete the matching records" : "Set State on the matching records"}
        deletes={deletes ? (n) => `Delete ${n} records that match this search?` : undefined}
        question={() => (deletes ? null : "Set State to Won on 3 records?")}
        confirmLabel={() => "Go"}
        total={3}
        collect={async () => ({ rows: [], total: 0, truncated: false, cancelled: false })}
        apply={async (row) => ({ id: row.id, label: "", status: "done" })}
        labelOf={() => ""}
        noun={() => "leads"}
        onClose={() => {}}
        onDone={() => {}}
      />,
    ),
  );
  const dialog = document.body.querySelector('[role="alertdialog"]')!;
  const title = dialog.querySelector("h2")!.textContent;
  const lines = [...dialog.querySelectorAll("p")].map((p) => p.textContent);
  act(() => root.unmount());
  document.body.replaceChildren();
  return [title, ...lines];
}

it("asks the question of all matching records as the title", async () => {
  expect(await askedOfAll(true)).toEqual([
    "Delete 3 records that match this search?",
    "This cannot be undone.",
    "Records that others still use are kept, and you will see which ones.",
  ]);
  expect(await askedOfAll(false)).toEqual([
    "Set State on the matching records",
    "Set State to Won on 3 records?",
    "Records that cannot be changed are skipped and listed afterwards.",
  ]);
});
