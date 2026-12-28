// @vitest-environment jsdom
// A person field suggests employees by name and stores their login (U240).
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { FieldMeta, ModelMeta, ModuleMeta } from "./api.ts";
import { DataProvider } from "./data.tsx";
import { Cell, FieldInput } from "./fields.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const f = (name: string): FieldMeta => ({
  name,
  kind: "text",
  description: "",
  class: "none",
  personal_data: false,
  required: false,
});
const employee: ModelMeta = {
  name: "hr_employee",
  description: "",
  can_create: false,
  can_update: false,
  can_delete: false,
  fields: [f("name"), f("user")],
  actions: [],
};
const modules: ModuleMeta[] = [{ id: "hr", name: "HR", models: [employee] }];

let container: HTMLDivElement;
let root: Root;

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  const rows = [
    { id: "e1", name: "Klara Brandt", user: "klara.brandt" },
    { id: "e2", name: "No login", user: "" },
  ];
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => new Response(JSON.stringify({ value: { rows, total: rows.length } }))),
  );
  container = document.body.appendChild(document.createElement("div"));
  root = createRoot(container);
});
afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
});

describe("a person field", () => {
  it("suggests the employees by name, to store the login", async () => {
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
          <FieldInput field={f("assignee")} value="" onChange={() => {}} />
          <FieldInput field={f("title")} value="" onChange={() => {}} />
          <FieldInput field={f("user")} value="" onChange={() => {}} />
          <Cell field={f("assignee")} value="klara.brandt" />
        </DataProvider>,
      );
    });
    for (let i = 0; i < 5; i++)
      await act(async () => {
        await new Promise((done) => setTimeout(done, 0));
      });
    const [assignee, title, user] = [...container.querySelectorAll("input")];
    const list = document.getElementById(assignee!.getAttribute("list")!)!;
    expect([...list.querySelectorAll("option")].map((o) => [o.value, o.textContent])).toEqual([
      ["klara.brandt", "Klara Brandt"],
    ]);
    expect(title!.getAttribute("list")).toBeNull();
    // An employee's login belongs to one employee: none is suggested for it.
    expect(user!.getAttribute("list")).toBeNull();
    // The cell names the person, with the login as its tooltip (U235).
    const cell = container.querySelector("[title='klara.brandt']");
    expect(cell?.textContent).toBe("Klara Brandt");
  });
});
