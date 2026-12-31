// @vitest-environment jsdom
// The side menu of Connectors names a list as its page heading does (U042).
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { ModelMeta, ModuleMeta } from "../api.ts";
import { DataProvider } from "../data.tsx";
import type { Route } from "../route.ts";
import { ConnectorsNav } from "./ConnectorsApp.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const model = (name: string, plural?: string) =>
  ({ name, plural, description: "", fields: [], actions: [] }) as unknown as ModelMeta;

it("names each list as the page it opens does", async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  const module = {
    id: "connectors",
    name: "Connectors",
    models: [
      model("connection", "Connections"),
      model("data_flow_log", "Activity"),
      model("sync_run"),
      model("consent", "Consents"),
      model("processing_register"),
      model("egress_policy", "Allowed destinations"),
    ],
  } as ModuleMeta;
  const app = { id: "connectors", name: "Connectors", color: "#000000", module };
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  await act(async () =>
    root.render(
      <DataProvider
        token="t"
        modules={[module]}
        apps={[app]}
        notify={() => {}}
        confirm={async () => true}
        linkFor={() => null}
      >
        <ConnectorsNav app={app} route={{ model: "" } as Route} />
      </DataProvider>,
    ),
  );
  const names = [...host.querySelectorAll("a")].map((a) => a.textContent);
  for (const name of ["Connections", "Activity", "Sync runs", "Consents", "Allowed destinations"])
    expect(names).toContain(name);
  expect(names).not.toContain("Data flow log");
  await act(async () => root.unmount());
  host.remove();
});

it("lists only installed and authorized provider extension models under Connectors", async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  const module = {
    id: "connectors",
    name: "Connectors",
    models: [model("connection")],
  } as ModuleMeta;
  const provider = {
    id: "discord_connector",
    name: "Discord Connector",
    launcher: false,
    models: [model("discord_connector_message", "Messages")],
  } as ModuleMeta;
  const app = { id: "connectors", name: "Connectors", color: "#000000", module };
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  await act(async () =>
    root.render(
      <DataProvider
        token="t"
        modules={[module, provider]}
        apps={[app]}
        notify={() => {}}
        confirm={async () => true}
        linkFor={() => null}
      >
        <ConnectorsNav app={app} route={{ model: "discord_connector_message" } as Route} />
      </DataProvider>,
    ),
  );
  const link = host.querySelector('a[href="#/connectors/discord_connector_message"]');
  expect(link?.textContent).toBe("Messages");
  expect(link?.getAttribute("aria-current")).toBe("page");
  expect(host.textContent).toContain("Discord Connector");
  expect(host.textContent).not.toContain("Telegram Connector");
  await act(async () => root.unmount());
  host.remove();
});
