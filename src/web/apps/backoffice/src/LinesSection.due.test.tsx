// @vitest-environment jsdom
// The list of records inside another record warns about a date as the lists do (U152): an expired
// certificate in a folder does not look fine.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { FieldMeta, ModelMeta, ModuleMeta } from "./api.ts";
import { DataProvider } from "./data.tsx";
import { LinesSection } from "./LinesSection.tsx";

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
const base = { description: "", can_create: true, can_update: true, can_delete: true, actions: [] };
const doc: ModelMeta = {
  ...base,
  name: "doc",
  fields: [
    field("folder_id", { kind: "ref", to: "folder", required: true }),
    field("title"),
    field("expires_on", { kind: "date", ui: { warn_before_days: 30 } }),
  ],
};
const folder: ModelMeta = {
  ...base,
  name: "folder",
  fields: [field("name")],
  children: [{ model: "doc", via: "folder_id", shape: "list" }],
};
const modules: ModuleMeta[] = [{ id: "documents", name: "Documents", models: [folder, doc] }];

let container: HTMLDivElement;
let root: Root;

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  const rows = [{ id: "d1", folder_id: "f1", title: "Fire safety", expires_on: "2020-12-01" }];
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => new Response(JSON.stringify({ value: { rows, total: 1 } }))),
  );
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
  vi.unstubAllEnvs();
  vi.useRealTimers();
});

/** The folder's page with its one document. */
async function show() {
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
        <LinesSection
          model={folder}
          fields={folder.fields}
          row={{ id: "f1" }}
          creating={false}
          canEdit
          busy={false}
          save={async () => "f1"}
        />
      </DataProvider>,
    );
  });
  for (let i = 0; i < 5; i++)
    await act(async () => {
      await new Promise((done) => setTimeout(done, 0));
    });
}

describe("the records inside a record", () => {
  it("takes the device's day while the instance has no zone (D127)", async () => {
    // UTC+14: the device is a day ahead of UTC, and the date that UTC still counts has passed.
    vi.stubEnv("TZ", "Pacific/Kiritimati");
    vi.useFakeTimers({ now: new Date("2020-12-01T11:00:00Z"), toFake: ["Date"] });
    await show();
    expect(container.querySelector(".lines-rec-meta .due.past")).not.toBeNull();
  });

  it("shows a date that has passed as overdue", async () => {
    await show();
    expect(container.querySelector(".lines-rec-meta .due.past")).not.toBeNull();
  });
});
