// @vitest-environment jsdom
// How `App` treats a read of the instance settings that fails (audit, settings leftovers). The page
// reads them with the metadata before the first screen. A read that failed used to become `{}`, and the
// workspace was drawn from defaults: the instance's language and currency were dropped, the theme was
// the built-in one and every screen that shows a setting (the assistant's autonomy among them) showed
// the default as if it were the choice. A failed read is now a failed load, with the screen that has a
// "Try again", exactly as a failed read of the metadata is.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { App } from "./App.tsx";
// A page of its own chunk: loaded here, so that it is there when the workspace opens on it.
import "./Customize.tsx";
import { setProductDocsHidden } from "./productDocs.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;
// Whether `setting.get` answers, and what the metadata call says about the session.
let settingsDown: boolean;
let metaStatus: number;
let metaBody: unknown;
/** The settings text the stub server holds. */
let stored: string;

/** What only an administrator is told: the platform module lists the installed modules. */
const ADMIN = {
  modules: [
    {
      id: "platform",
      name: "Customize",
      models: [
        {
          name: "module",
          description: "",
          can_create: false,
          can_update: false,
          can_delete: false,
          fields: [],
          actions: [],
        },
      ],
    },
  ],
};

beforeEach(() => {
  settingsDown = false;
  metaStatus = 200;
  metaBody = { modules: [] };
  stored = '{"language":"en"}';
  history.replaceState(null, "", "/");
  sessionStorage.setItem("obop-token", "tok");
  sessionStorage.setItem("obop-user", "ann@example.test");
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      const path = new URL(url, "http://localhost").pathname;
      const reply = (status: number, json: unknown) =>
        new Response(JSON.stringify(json), { status });
      if (path === "/api/meta") return reply(metaStatus, metaBody);
      if (path === "/api/setting/get")
        return settingsDown
          ? reply(500, { error: "down" })
          : reply(200, { value: { value: stored } });
      if (path === "/api/setting/update") {
        stored = (JSON.parse(String(init!.body)) as { value: string }).value;
        return reply(200, { value: { value: stored } });
      }
      return reply(404, { error: `no ${path}` });
    }),
  );
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
  setProductDocsHidden(false);
  document.documentElement.removeAttribute("style");
  sessionStorage.clear();
  vi.unstubAllGlobals();
});

async function settle() {
  for (let i = 0; i < 6; i++) {
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
  }
}

const button = (name: string) =>
  [...container.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === name);

describe("the first load of the workspace", () => {
  it("draws the workspace when the metadata and the settings are read", async () => {
    await act(async () => root.render(<App />));
    await settle();
    expect(container.textContent).not.toContain("Could not load your workspace");
    expect(container.querySelector("button.avatar-btn")).not.toBeNull();
  });

  it("is a failed load, with a way to try again, when the settings cannot be read", async () => {
    settingsDown = true;
    await act(async () => root.render(<App />));
    await settle();
    expect(container.textContent).toContain("Could not load your workspace");
    // Nothing of the workspace is drawn from defaults, and the session is still there.
    expect(container.querySelector("button.avatar-btn")).toBeNull();
    expect(sessionStorage.getItem("obop-token")).toBe("tok");
    // The server is back: Try again draws the workspace.
    settingsDown = false;
    await act(async () => button("Try again")!.click());
    await settle();
    expect(container.textContent).not.toContain("Could not load your workspace");
    expect(container.querySelector("button.avatar-btn")).not.toBeNull();
  });
});

describe("settings the server holds and nobody can read", () => {
  it("do not lock everybody out: the workspace opens on the defaults", async () => {
    stored = "not json at all";
    await act(async () => root.render(<App />));
    await settle();
    expect(container.textContent).not.toContain("Could not load your workspace");
    expect(container.querySelector("button.avatar-btn")).not.toBeNull();
  });

  it("are said to an administrator in Customize, until they are mended", async () => {
    stored = "not json at all";
    metaBody = ADMIN;
    history.replaceState(null, "", "/#/customize/theme");
    await act(async () => root.render(<App />));
    await settle();
    const said = "The settings of this instance cannot be read";
    expect(container.textContent).toContain(said);
    await act(async () => button("Start again from the defaults")!.click());
    await act(async () =>
      [...document.querySelectorAll<HTMLButtonElement>("[role=alertdialog] button")]
        .find((b) => b.textContent === "Start again")!
        .click(),
    );
    await settle();
    expect(stored).toBe("{}");
    expect(container.textContent).not.toContain(said);
  });
});

describe("a theme chosen in Customize", () => {
  it("is the person's own: it stays through other saves and another instance theme, until reset", async () => {
    const accent = () => document.documentElement.style.getPropertyValue("--accent-h");
    metaBody = ADMIN;
    history.replaceState(null, "", "/#/customize/theme");
    await act(async () => root.render(<App />));
    await settle();
    const instance = accent();
    const swatches = [...container.querySelectorAll<HTMLButtonElement>("button.swatch")];
    const pick = swatches.find((b) => b.getAttribute("aria-pressed") === "false")!;
    await act(async () => pick.click());
    const tried = accent();
    expect(tried).not.toBe(instance);
    expect(JSON.parse(localStorage.getItem("obop-theme")!).accent).toBeTruthy();
    // The language of the instance is saved: nothing was said about the theme.
    await act(async () => button("Set instance default")!.click());
    await settle();
    expect(JSON.parse(stored)).toMatchObject({ currency: "EUR" });
    expect(accent()).toBe(tried);
    // Another administrator's theme comes with the next save: the person's own still wins.
    stored = JSON.stringify({ ...JSON.parse(stored), theme: { accent: "#0a7a3c" } });
    await act(async () => button("Set instance default")!.click());
    await settle();
    expect(accent()).toBe(tried);
    await act(async () => button("Reset mine")!.click());
    expect(accent()).not.toBe(tried);
    expect(localStorage.getItem("obop-theme")).toBeNull();
  });

  it("is what everybody sees once it is set for everyone, whatever the person had saved before", async () => {
    localStorage.setItem("obop-theme", JSON.stringify({ accent: "#0a7a3c" }));
    try {
      metaBody = ADMIN;
      history.replaceState(null, "", "/#/customize/theme");
      await act(async () => root.render(<App />));
      await settle();
      const accent = () => document.documentElement.style.getPropertyValue("--accent-h");
      const mine = accent();
      await act(async () =>
        [...container.querySelectorAll<HTMLButtonElement>("button.swatch")][0]!.click(),
      );
      const chosen = accent();
      expect(chosen).not.toBe(mine);
      await act(async () => button("Set for everyone")!.click());
      await settle();
      expect(accent()).toBe(chosen);
    } finally {
      localStorage.removeItem("obop-theme");
    }
  });
});
