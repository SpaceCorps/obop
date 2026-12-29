// @vitest-environment jsdom
// Every key the list, the board and the record panel handle has a row in the table, and the ? key
// opens the dialog unless the person turned it off (U114).
import { readFileSync } from "node:fs";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import { ShortcutsHost } from "./Shortcuts.tsx";
import { SHORTCUTS } from "./shortcuts.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const SHOWN: Record<string, string> = {
  ArrowUp: "↑",
  ArrowDown: "↓",
  ArrowLeft: "←",
  ArrowRight: "→",
  " ": "Space",
  Escape: "Esc",
};

/** The keys a source file compares `key` with. */
const handled = (file: string): string[] => {
  const code = readFileSync(new URL(file, import.meta.url), "utf8");
  const plain = [...code.matchAll(/\bkey\s*[!=]==\s*"([A-Z][A-Za-z0-9]*| )"/g)].map((m) => m[1]!);
  const letters = [...code.matchAll(/\bkey\.toLowerCase\(\)\s*===\s*"([a-z])"/g)].map((m) =>
    m[1]!.toUpperCase(),
  );
  return [...plain, ...letters].map((k) => SHOWN[k] ?? k);
};

const listed = (place: string) =>
  SHORTCUTS.filter((s) => s.where === place || s.where === "Everywhere").flatMap((s) =>
    s.keys.map((k) => k.replace("mod+", "")),
  );

describe("the shortcut table", () => {
  it.each([
    ["List", "./views/ListView.tsx"],
    ["Kanban board", "./views/KanbanView.tsx"],
    ["Record panel", "./RecordPanel.tsx"],
  ])("names every key the %s handles", (place, file) => {
    const keys = handled(file);
    expect(keys.length).toBeGreaterThan(2);
    expect(keys.filter((k) => !listed(place).includes(k))).toEqual([]);
  });
});

describe("the ? key", () => {
  let host: HTMLDivElement;
  let root: Root;
  beforeEach(async () => {
    provideCatalogue("en", {});
    await setLanguage("en", false);
    localStorage.clear();
    host = document.body.appendChild(document.createElement("div"));
    root = createRoot(host);
    await act(async () => root.render(<ShortcutsHost />));
  });
  afterEach(async () => {
    await act(async () => root.unmount());
    document.body.innerHTML = "";
  });

  const ask = (on: EventTarget) =>
    act(async () => {
      on.dispatchEvent(new KeyboardEvent("keydown", { key: "?", bubbles: true, cancelable: true }));
    });
  const dialog = () => document.querySelector('[role="dialog"]');

  it("opens the list, but not while typing", async () => {
    const input = document.body.appendChild(document.createElement("input"));
    await ask(input);
    expect(dialog()).toBeNull();
    await ask(document.body);
    expect(dialog()?.textContent).toContain("Move between cards and columns.");
  });

  it("is stacked on a phone, each sentence on a line of its own", async () => {
    await ask(document.body);
    const table = dialog()!.querySelector("table")!;
    expect(table.classList).toContain("stack-sm");
    const does = [...table.querySelectorAll("tbody td:last-child")];
    expect(does.length).toBe(SHORTCUTS.length);
    expect(does.every((td) => td.classList.contains("cell-wide"))).toBe(true);
  });

  it("can be turned off", async () => {
    await ask(document.body);
    const off = dialog()!.querySelector<HTMLInputElement>('input[type="checkbox"]')!;
    await act(async () => off.click());
    const close = dialog()!.querySelector<HTMLButtonElement>('button[aria-label="Close"]')!;
    await act(async () => close.click());
    await ask(document.body);
    expect(dialog()).toBeNull();
  });
});
