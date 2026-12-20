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
import { setProductDocsHidden } from "./productDocs.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;
// Whether `setting.get` answers, and what the metadata call says about the session.
let settingsDown: boolean;
let metaStatus: number;
let metaBody: unknown;

beforeEach(() => {
  settingsDown = false;
  metaStatus = 200;
  metaBody = { modules: [] };
  history.replaceState(null, "", "/");
  sessionStorage.setItem("obop-token", "tok");
  sessionStorage.setItem("obop-user", "ann@example.test");
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string) => {
      const path = new URL(url, "http://localhost").pathname;
      const reply = (status: number, json: unknown) =>
        new Response(JSON.stringify(json), { status });
      if (path === "/api/meta") return reply(metaStatus, metaBody);
      if (path === "/api/setting/get")
        return settingsDown
          ? reply(500, { error: "down" })
          : reply(200, { value: { value: '{"language":"en"}' } });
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
