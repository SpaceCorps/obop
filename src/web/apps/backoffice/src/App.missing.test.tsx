// @vitest-environment jsdom
// An address that leads nowhere for this person (U032, U105): a page that does not exist, or that
// they may not open, shows the launcher with one sentence above it. The sentence is the same in both
// cases, so it does not tell which pages exist. `#/` stays the plain launcher.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { App } from "./App.tsx";
import { Customize } from "./Customize.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const MISSED = "This page does not exist, or you may not open it. Ask an administrator for access.";

const lead = {
  name: "lead",
  title: "Lead",
  fields: [{ name: "name", kind: "text", required: true }],
  operations: ["list", "get"],
  actions: [],
};

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  history.replaceState(null, "", "/");
  sessionStorage.setItem("obop-token", "tok");
  sessionStorage.setItem("obop-user", "sam@example.test");
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string) => {
      const path = new URL(url, "http://localhost").pathname;
      const reply = (status: number, json: unknown) =>
        new Response(JSON.stringify(json), { status });
      if (path === "/api/meta")
        return reply(200, { modules: [{ id: "crm", name: "CRM", models: [lead] }] });
      if (path === "/api/setting/get") return reply(200, { value: { value: "{}" } });
      if (path === "/api/instance_brand/get") return reply(200, { value: { set: false } });
      if (path.endsWith("/search")) return reply(200, { value: { rows: [], total: 0 } });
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

async function open(address: string) {
  history.replaceState(null, "", `/${address}`);
  await act(async () => root.render(<App />));
  await settle();
}

const heading = () => [...container.querySelectorAll("h1")].map((h) => h.textContent);
const notices = () =>
  [...container.querySelectorAll(".notice")].map((n) => n.textContent?.trim() ?? "");

describe("an address that leads nowhere", () => {
  it.each([
    ["an app the person has no right to", "#/accounting/journal_entry?view=list"],
    ["a record of one", "#/connectors/connection?id=abc"],
    ["an address that never existed", "#/nothing/here"],
    ["a part of Customize for administrators", "#/customize/modules"],
    ["Customize without a tab", "#/customize"],
  ])("says so above the launcher: %s", async (_, address) => {
    await open(address);
    expect(heading()).toContain("Your apps");
    expect(notices()).toContain(MISSED);
    expect(location.hash).toBe(address);
  });

  it("says nothing on the start page", async () => {
    for (const address of ["", "#/"]) {
      await open(address);
      expect(heading(), address).toContain("Your apps");
      expect(notices(), address).not.toContain(MISSED);
    }
  });

  it("says nothing about an app the person has", async () => {
    await open("#/crm/lead?view=list");
    expect(notices()).not.toContain(MISSED);
  });

  it("says so above the app's own list for a page the app does not have", async () => {
    await open("#/crm/nothing");
    expect(container.querySelector(".crumbs strong")?.textContent).toBe("Leads");
    expect(notices()).toContain(MISSED);
    expect(location.hash).toBe("#/crm/nothing");
  });
});

describe("the Drive's page in Documents", () => {
  const file = {
    name: "documents_document",
    title: "Document",
    fields: [{ name: "attachment", kind: "file", required: false }],
    operations: ["list", "get"],
    actions: [],
  };
  let answer: (status: Response) => void;
  const server = (connected: boolean) =>
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string) => {
        const path = new URL(url, "http://localhost").pathname;
        const reply = (json: unknown) => new Response(JSON.stringify(json), { status: 200 });
        if (path === "/api/meta")
          return reply({ modules: [{ id: "documents", name: "Documents", models: [file] }] });
        if (path === "/api/setting/get") return reply({ value: { value: "{}" } });
        if (path === "/api/instance_brand/get") return reply({ value: { set: false } });
        if (path === "/api/drive/status")
          return new Promise<Response>((done) => {
            answer = () => done(reply({ connected, may_browse: connected }));
          });
        if (path.startsWith("/api/drive/")) return reply({ files: [], drives: [] });
        if (path.endsWith("/search")) return reply({ value: { rows: [], total: 0 } });
        return reply({ value: [], denied: [] });
      }),
    );

  it("is not called missing before the Drive's status is known, and is once no Drive is there", async () => {
    server(false);
    await open("#/documents/drive");
    expect(notices()).not.toContain(MISSED);
    await act(async () => answer(new Response()));
    await settle();
    expect(notices()).toContain(MISSED);
  });

  it("shows the Drive when one is connected", async () => {
    server(true);
    await open("#/documents/drive");
    await act(async () => answer(new Response()));
    await settle();
    expect(notices()).not.toContain(MISSED);
    expect(heading()).toContain("Google Drive");
  });
});

describe("a Customize tab that does not exist", () => {
  const none = () => {};
  const customize = (tab: string) =>
    act(async () =>
      root.render(
        <Customize
          token="tok"
          tab={tab}
          section=""
          anchor=""
          apps={[]}
          modules={[]}
          settings={{}}
          isAdmin
          me="ann@example.test"
          modulesRoute={{ tab: "installed", id: "", panel: "overview" }}
          goModules={none}
          go={none}
          goSection={none}
          goAnchor={none}
          onSettings={none}
          onModulesChanged={none}
          notify={none}
        />,
      ),
    );

  it("says so on the tab shown instead", async () => {
    await customize("nonsense");
    expect(notices()).toContain(MISSED);
    // In the wrapper that keeps it off the tab's first heading.
    expect(container.querySelector(".content > .missed-page")?.textContent).toContain(MISSED);
  });

  it("says nothing about the tabs that are there, or a model managed on one", async () => {
    for (const tab of ["", "theme", "module"]) {
      await customize(tab);
      expect(notices(), tab).not.toContain(MISSED);
    }
  });
});
