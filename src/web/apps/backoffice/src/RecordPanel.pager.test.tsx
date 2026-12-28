// @vitest-environment jsdom
// The pager of an open record counts over the whole list and goes on past the loaded page (U206).
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { ModelMeta, ModuleMeta, Row } from "./api.ts";
import type { App } from "./Chrome.tsx";
import { DataProvider } from "./data.tsx";
import { ModelPage } from "./ModelPage.tsx";
import type { Route } from "./route.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const thing: ModelMeta = {
  name: "thing",
  description: "",
  can_create: false,
  can_update: false,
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
const modules: ModuleMeta[] = [{ id: "x", name: "X", models: [thing] }];
const app: App = { id: "x", name: "X", color: "#000000", module: modules[0]! };
const records: Row[] = Array.from({ length: 135 }, (_, i) => ({
  id: `r${i + 1}`,
  title: `Record ${i + 1}`,
}));

let container: HTMLDivElement;
let root: Root;

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  localStorage.clear();
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      const [, , verb] = /\/api\/(\w+)\/(\w+)/.exec(String(url))!;
      const body = JSON.parse(String(init?.body ?? "{}")) as {
        id?: string;
        offset?: number;
        limit?: number;
      };
      if (verb === "get") return Response.json({ value: records.find((r) => r.id === body.id) });
      const offset = body.offset ?? 0;
      return Response.json({
        value: { rows: records.slice(offset, offset + (body.limit ?? 100)), total: 135 },
      });
    }),
  );
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  document.body.replaceChildren();
  vi.unstubAllGlobals();
});

function Page() {
  const [route, setRoute] = useState<Route>({
    app: "x",
    model: "thing",
    view: "list",
    id: "r100",
    tab: "",
    st: "",
    page: "",
    section: "",
    full: "",
    field: "",
    week: "",
  });
  return (
    <ModelPage
      app={app}
      model={thing}
      route={route}
      go={(r) => setRoute({ ...route, id: "", page: "", ...r })}
    />
  );
}

const until = async (done: () => boolean) => {
  for (let i = 0; i < 300 && !done(); i++)
    await act(async () => {
      await new Promise((next) => setTimeout(next, 20));
    });
};
const pos = () => container.querySelector(".rec-pos")?.textContent;
const heading = () => container.querySelector(".record h2")?.textContent;
const press = async (label: string) => {
  const button = container.querySelector<HTMLButtonElement>(`[aria-label^="${label}"]`)!;
  expect(button.disabled).toBe(false);
  await act(async () => button.click());
};

describe("the pager of a record of a long list", () => {
  it("counts the whole list and goes on to the next page and back", async () => {
    await act(async () => {
      root.render(
        <DataProvider
          token="t"
          modules={modules}
          apps={[app]}
          notify={() => {}}
          confirm={async () => true}
          linkFor={() => null}
        >
          <Page />
        </DataProvider>,
      );
    });
    await until(() => pos() === "100 / 135");
    expect(pos()).toBe("100 / 135");
    await press("Next record");
    await until(() => pos() === "101 / 135");
    expect([pos(), heading()]).toEqual(["101 / 135", "Record 101"]);
    await press("Previous record");
    await until(() => pos() === "100 / 135");
    expect([pos(), heading()]).toEqual(["100 / 135", "Record 100"]);
  }, 60_000);
});
