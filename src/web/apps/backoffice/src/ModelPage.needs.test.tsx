// @vitest-environment jsdom
// A step picked in a list cell that asks for something the record does not hold (why an entry is
// sent back, U231) is taken on the record: the cell opens it and writes nothing.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { ModelMeta, ModuleMeta, Row } from "./api.ts";
import type { App } from "./Chrome.tsx";
import { DataProvider } from "./data.tsx";
import { ModelPage } from "./ModelPage.tsx";
import type { Route } from "./route.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const base = { class: "none", description: "", personal_data: false };
const model = {
  name: "entry",
  description: "",
  can_create: false,
  can_update: true,
  can_delete: false,
  fields: [
    { ...base, name: "title", kind: "text", required: true },
    {
      ...base,
      name: "state",
      kind: "select",
      required: true,
      governed: true,
      options: ["draft", "submitted"],
    },
    { ...base, name: "reason", kind: "longtext", required: false, readonly: true },
  ],
  actions: [
    {
      id: "entry.send_back",
      description: "",
      needs_approval: false,
      field: "state",
      from: "submitted",
      to: "draft",
      ui: { needs: ["reason"] },
    },
  ],
} as unknown as ModelMeta;

const route: Route = {
  app: "x",
  model: "entry",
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

let container: HTMLDivElement;
let root: Root;
let rows: Row[];
let asked: string[];
const notify = vi.fn();
const go = vi.fn();

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  localStorage.clear();
  asked = [];
  notify.mockClear();
  go.mockClear();
  rows = [{ id: "r1", title: "Paint", state: "submitted" } as Row];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string) => {
      asked.push(String(url));
      return Response.json({ value: { rows, total: rows.length }, denied: [] });
    }),
  );
  vi.stubGlobal("matchMedia", () => ({
    matches: false,
    addEventListener: () => {},
    removeEventListener: () => {},
  }));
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
  for (let i = 0; i < 5; i++) await act(async () => new Promise((r) => setTimeout(r, 0)));
};

async function show() {
  const module = { id: "x", name: "X", models: [model] } as unknown as ModuleMeta;
  const app: App = { id: "x", name: "X", color: "#000000", module };
  await act(async () => {
    root.render(
      <DataProvider
        token="t"
        modules={[module]}
        apps={[app]}
        notify={notify}
        confirm={async () => true}
        linkFor={() => null}
      >
        <ModelPage app={app} model={model} route={route} go={go} />
      </DataProvider>,
    );
  });
  await settle();
}

describe("a state picked in a list cell that needs a reason", () => {
  it("opens the record, writes nothing and does not say it saved", async () => {
    await show();
    const cell = container.querySelector<HTMLElement>('td[data-f="state"]')!;
    await act(async () => {
      cell.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 2 }));
    });
    const select = cell.querySelector("select")!;
    await act(async () => {
      select.value = "draft";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await settle();
    expect(go).toHaveBeenCalledWith(expect.objectContaining({ id: "r1" }), expect.anything());
    expect(asked.filter((u) => /\/entry\/(update|send_back)$/.test(u))).toEqual([]);
    expect(notify).not.toHaveBeenCalled();
    expect(cell.querySelector("select")).toBeNull();
  });
});
