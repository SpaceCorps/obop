// @vitest-environment jsdom
// An app's settings page stands inside the Configuration group, not below the whole menu (U070).
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import { AppNav } from "./App.tsx";
import type { ModuleMeta } from "./api.ts";
import { appPages, type AppCtx, type NavLink } from "./extensions.ts";
import "./registrations/expenses.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const app = {
  id: "expenses",
  name: "Expenses",
  color: "#444444",
  module: {
    id: "expenses",
    name: "Expenses",
    models: [{ name: "expenses_expense", fields: [], actions: [] }],
  } as unknown as ModuleMeta,
};

const settings = (current: boolean): NavLink => ({
  key: "settings",
  label: "Settings",
  href: "#/expenses/settings",
  current,
});

it("draws an app's settings inside Configuration, open on its own page", async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  const show = (config: NavLink[]) =>
    act(async () =>
      root.render(
        <AppNav
          app={app}
          route={{ app: "expenses", model: "" } as never}
          current={undefined}
          overview={false}
          user="u"
          config={config}
        />,
      ),
    );
  const link = () => [...host.querySelectorAll("a")].find((a) => a.textContent === "Settings");
  await show([settings(false)]);
  const toggle = host.querySelector<HTMLButtonElement>(".side-group > button")!;
  expect(toggle.textContent).toContain("Configuration");
  expect(link()).toBeUndefined();
  await act(async () => toggle.click());
  expect(link()?.closest(".side-group")).toBeTruthy();
  await act(async () => toggle.click());
  await show([settings(true)]);
  expect(link()?.getAttribute("aria-current")).toBe("page");

  const made = appPages.expenses!.use({ app, route: { model: "" } } as unknown as AppCtx);
  expect(made.navConfig?.map((l) => l.label)).toEqual(["Settings"]);
  expect(made.navAfter).toBeUndefined();
  await act(async () => root.unmount());
  host.remove();
});
