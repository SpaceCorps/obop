// @vitest-environment jsdom
// What the browser tab says (U052, WCAG 2.4.2): the page, its app and the workspace, so that tabs
// can be told apart and a screen reader hears where it is. Never the text of a record.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { App } from "./App.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const lead = {
  name: "crm_lead",
  plural: "Leads",
  description: "",
  fields: [{ name: "name", kind: "text", required: true, class: "none", description: "" }],
  actions: [],
};

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  history.replaceState(null, "", "/");
  document.head.innerHTML = "<title>obop</title>";
  sessionStorage.setItem("obop-token", "tok");
  sessionStorage.setItem("obop-user", "ann@example.test");
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string) => {
      const path = new URL(url, "http://localhost").pathname;
      const reply = (status: number, json: unknown) =>
        new Response(JSON.stringify(json), { status });
      if (path === "/api/auth/users") return reply(200, { users: [] });
      if (path === "/api/meta")
        return reply(200, {
          modules: [
            { id: "crm", name: "CRM", models: [lead] },
            {
              id: "connectors",
              name: "Connectors",
              models: [{ ...lead, name: "connection", plural: "Connections" }],
            },
            {
              id: "platform",
              name: "Platform",
              models: [{ name: "module", description: "", fields: [], actions: [] }],
            },
          ],
        });
      if (path === "/api/setting/get") return reply(200, { value: { value: "{}" } });
      if (path === "/api/instance_brand/get") return reply(200, { value: { set: false } });
      if (path === "/api/crm_lead/get")
        return reply(200, { value: { id: "l1", name: "Secret Deal" }, denied: [] });
      if (path.endsWith("/search"))
        return reply(200, { value: { rows: [], total: 0 }, denied: [] });
      return reply(200, { value: [], denied: [] });
    }),
  );
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
  sessionStorage.clear();
  localStorage.clear();
  document.head.innerHTML = "";
  history.replaceState(null, "", "/");
  vi.unstubAllGlobals();
});

async function settle() {
  for (let i = 0; i < 8; i++) {
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
  }
}

async function go(address: string) {
  await act(async () => {
    history.pushState(null, "", `/${address}`);
    window.dispatchEvent(new HashChangeEvent("hashchange"));
  });
  await settle();
  return document.title;
}

async function start() {
  await act(async () => root.render(<App />));
  await settle();
}

describe("the title of the tab", () => {
  it("names the page, the app and the workspace, never a record", async () => {
    await start();
    expect(document.title).toBe("obop");
    expect(await go("#/crm")).toBe("CRM · obop");
    expect(await go("#/crm/crm_lead?view=list")).toBe("Leads · CRM · obop");
    expect(await go("#/crm/crm_lead?id=l1")).toBe("Leads · CRM · obop");
    expect(await go("#/customize/theme?tab=theme")).toBe("Theme · Customize · obop");
    expect(await go("#/customize/user_account")).toBe("People · Customize · obop");
    expect(await go("#/nothing/here")).toBe("obop");
    expect(await go("#/")).toBe("obop");
  });

  it("names the pages of Connectors, which draws its own sidebar", async () => {
    await start();
    expect(await go("#/connectors/catalog")).toBe("Catalog · Connectors · obop");
    expect(await go("#/connectors/connection")).toBe("Connections · Connectors · obop");
    // The app's home and a page it does not have show the overview, which the app alone names.
    expect(await go("#/connectors")).toBe("Connectors · obop");
    expect(await go("#/connectors/nothing")).toBe("Connectors · obop");
  });

  it("names the workspace of the brand", async () => {
    const meta = document.createElement("meta");
    meta.name = "obop-brand";
    meta.content = JSON.stringify({ name: "Tidewerk", slug: "tidewerk", v: "" });
    document.head.append(meta);
    await start();
    expect(await go("#/crm/crm_lead?view=list")).toBe("Leads · CRM · Tidewerk");
  });

  it("is the workspace alone on the sign-in page", async () => {
    sessionStorage.clear();
    history.replaceState(null, "", "/#/crm/crm_lead");
    await start();
    expect(document.title).toBe("obop");
  });
});
