// @vitest-environment jsdom
// An installed app is opened from its module card and its panel (U044).
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { ModuleMeta } from "../api.ts";
import type { App } from "../Chrome.tsx";
import { DataProvider } from "../data.tsx";
import { ModuleButtons, ModuleCard } from "./ModuleCard.tsx";
import { normalize } from "./data.ts";
import type { Row } from "./types.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const app = (id: string, launcher?: boolean): App => ({
  id,
  name: id,
  color: "#000000",
  module: { id, name: id, launcher, models: [] } as unknown as ModuleMeta,
});
const nothing = () => {};
const actions = {
  onInstall: nothing,
  onUpdate: nothing,
  onUninstall: nothing,
  onRollback: nothing,
  onUpdateAll: nothing,
};

it("links an installed app that is on the launcher, on either tab", async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  const open = async (row: Partial<Row>, kind: "installed" | "market") => {
    await act(async () =>
      root.render(
        <DataProvider
          token="t"
          modules={[]}
          apps={[app("crm"), app("core", false)]}
          notify={nothing}
          confirm={async () => true}
          linkFor={() => null}
        >
          <ModuleButtons row={row as Row} kind={kind} actions={actions} />
        </DataProvider>,
      ),
    );
    return [...host.querySelectorAll("a")].find((a) => a.textContent === "Open");
  };
  expect((await open({ id: "crm" }, "installed"))?.getAttribute("href")).toContain("crm");
  expect(await open({ id: "crm", installed: true }, "market")).toBeTruthy();
  expect(await open({ id: "crm", source: "builtin" }, "installed")).toBeTruthy();
  expect(await open({ id: "core", source: "builtin" }, "installed")).toBeUndefined();
  expect(await open({ id: "sales", installed: false, compatible: true }, "market")).toBeUndefined();
  await act(async () => root.unmount());
  host.remove();
});

it("labels an independent extension and shows optional interoperability without an app link", async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  const row = normalize({
    id: "connector_example",
    name: "Example connector",
    launcher: false,
    dependencies: [],
    supported_modules: [
      {
        id: "crm",
        name: "CRM",
        requirement: "^0.2",
        kind: "missing",
        installed_version: null,
        satisfied: false,
        available_version: null,
        available_satisfies: false,
        optional: true,
      },
    ],
  });
  await act(async () =>
    root.render(
      <ModuleCard
        row={row}
        kind="market"
        title={row.name}
        summary="An extension"
        core="0.2.6"
        nameOf={(id) => (id === "crm" ? "CRM" : id)}
        href="#/modules"
        selected={false}
        actions={actions}
      />,
    ),
  );
  expect(host.textContent).toContain("Extension");
  expect(host.textContent).toContain("Works with CRM");
  expect(host.textContent).toContain("Install");
  expect([...host.querySelectorAll("a")].some((a) => a.textContent === "Open")).toBe(false);
  await act(async () => root.unmount());
  host.remove();
});
