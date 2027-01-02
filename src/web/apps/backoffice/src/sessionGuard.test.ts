// @vitest-environment jsdom
import { act, createElement, StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import { applyTheme, DEFAULT_THEME, PALETTES } from "@obop/ui";
import { clearInstanceTheme, read, sessionCounter, useLateAnswer, write } from "./sessionGuard.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const KEY = "obop-token";
/** The browser blocks storage, as Chrome does it: already asking for it throws. */
const block = () =>
  vi.spyOn(globalThis, "sessionStorage", "get").mockImplementation(() => {
    throw new DOMException("denied", "SecurityError");
  });
afterEach(() => {
  vi.restoreAllMocks();
  write(KEY, "");
});

describe("the session counter", () => {
  it("tells work begun before a sign-out that it is stale", () => {
    const s = sessionCounter();
    const at = s.current();
    expect(s.live(at)).toBe(true);
    s.next();
    expect(s.live(at)).toBe(false);
    expect(s.live(s.current())).toBe(true);
  });
});

describe("what a session stores", () => {
  it("is in the storage of the browser, and removed from it", () => {
    write(KEY, "mine");
    expect([read(KEY), sessionStorage.getItem(KEY)]).toEqual(["mine", "mine"]);
    write(KEY, "");
    expect([read(KEY), sessionStorage.getItem(KEY)]).toEqual(["", null]);
  });

  it("is remembered where storage is blocked, until it is removed or replaced", () => {
    block();
    expect(read(KEY)).toBe("");
    write(KEY, "mine");
    expect(read(KEY)).toBe("mine");
    write(KEY, "other");
    expect(read(KEY)).toBe("other");
    write(KEY, "");
    expect(read(KEY)).toBe("");
  });

  it("is remembered where the browser only refuses to store it", () => {
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new DOMException("full", "QuotaExceededError");
    });
    write(KEY, "mine");
    expect(read(KEY)).toBe("mine");
  });

  it("stays removed when the browser could not remove it", () => {
    write(KEY, "mine");
    const blocked = block();
    write(KEY, "");
    blocked.mockRestore();
    expect(read(KEY)).toBe("");
  });

  it("follows the storage again once that works", () => {
    const blocked = block();
    write(KEY, "mine");
    blocked.mockRestore();
    write(KEY, "other");
    sessionStorage.removeItem(KEY);
    expect(read(KEY)).toBe("");
  });
});

describe.each([
  ["works", () => {}],
  ["is blocked", block],
])("an answer that comes late, where storage %s", (_, prepare) => {
  /** A component that asked with the token "mine". Strict mode mounts it twice, as the app does. */
  const asker = () => {
    let asked!: ReturnType<typeof useLateAnswer>;
    const Asker = () => {
      asked = useLateAnswer("mine");
      return null;
    };
    const root = createRoot(document.createElement("div"));
    act(() => root.render(createElement(StrictMode, null, createElement(Asker))));
    return { here: () => asked.here.current, signedIn: () => asked.signedIn(), root };
  };

  it("finds the component and its person, also when no session was stored", () => {
    prepare();
    const { here, signedIn, root } = asker();
    expect([here(), signedIn()]).toEqual([true, true]);
    act(() => root.unmount());
  });

  it.each([
    ["the same person", "mine", true],
    ["nobody", "", false],
    ["somebody else", "other", false],
  ])("finds %s signed in once the component is gone", (_who, token, same) => {
    prepare();
    write(KEY, "mine");
    const { here, signedIn, root } = asker();
    write(KEY, token);
    act(() => root.unmount());
    expect([here(), signedIn()]).toEqual([false, same]);
  });
});

describe("clearing the theme of the instance", () => {
  it("clears every named palette and its custom properties on sign-out", () => {
    const root = document.createElement("html");
    expect(PALETTES).toHaveLength(35);
    for (const p of PALETTES) {
      applyTheme({ ...DEFAULT_THEME, accent: p.hex, mode: p.mode, palette: p.name }, root);
      expect(root.dataset.palette).toBe(p.name);
      expect(root.style.getPropertyValue("--palette-card")).toBe(p.card);
      clearInstanceTheme(root);
      expect(root.dataset.customAccent).toBeUndefined();
      expect(root.dataset.palette).toBeUndefined();
      expect(root.style.length).toBe(0);
    }
  });

  it("leaves the page root as a fresh load has it", () => {
    const root = document.createElement("html");
    root.style.setProperty("--unrelated", "1");
    applyTheme({ ...DEFAULT_THEME, mode: "dark", density: "compact", radius: "round" }, root);
    expect(root.dataset.theme).toBe("dark");
    expect(root.style.getPropertyValue("--accent")).not.toBe("");
    clearInstanceTheme(root);
    expect(root.dataset.theme).toBeUndefined();
    expect(root.dataset.density).toBeUndefined();
    expect(root.dataset.radius).toBeUndefined();
    expect(root.style.getPropertyValue("--accent")).toBe("");
    expect(root.style.getPropertyValue("--accent-h")).toBe("");
    expect(root.style.getPropertyValue("--radius")).toBe("");
    expect(root.style.getPropertyValue("--unrelated")).toBe("1");
  });
});
