// @vitest-environment jsdom
// Where a calendar opens (popover.ts): whole under its field, else whole above it, else moved up
// inside the window; it scrolls only when the window itself is too low (U169).
import { act, useRef } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { useAnchored } from "./popover.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

/** The calendar's full height, as a browser would measure it. */
const TALL = 390;

let container: HTMLDivElement;
let root: Root;
let anchorAt = 0;

beforeEach(() => {
  Object.defineProperty(HTMLElement.prototype, "scrollHeight", {
    configurable: true,
    get: () => TALL,
  });
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(
    () => new DOMRect(100, anchorAt, 200, 40),
  );
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  delete (HTMLElement.prototype as { scrollHeight?: number }).scrollHeight;
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

function Calendar() {
  const anchor = useRef<HTMLDivElement>(null);
  const pop = useRef<HTMLDivElement>(null);
  useAnchored(true, anchor, pop, { minWidth: 280, matchWidth: false, whole: true });
  return (
    <>
      <div ref={anchor} />
      <div ref={pop} />
    </>
  );
}

async function open(windowHeight: number, top: number) {
  vi.stubGlobal("innerHeight", windowHeight);
  anchorAt = top;
  await act(async () => root.render(<Calendar />));
  return (container.lastElementChild as HTMLElement).style;
}

describe("a calendar near the edge of the window", () => {
  it("opens whole under its field when it fits there", async () => {
    const style = await open(800, 100);
    expect([style.top, style.overflow]).toEqual(["144px", ""]);
  });

  it("opens whole above it when only that fits", async () => {
    const style = await open(800, 600);
    expect(style.top).toBe("206px");
  });

  it("moves up inside the window when neither does", async () => {
    const style = await open(600, 250);
    expect([style.top, style.overflow]).toEqual(["202px", ""]);
  });

  it("scrolls only when the window itself is too low", async () => {
    const style = await open(300, 100);
    expect([style.top, style.maxBlockSize, style.overflow]).toEqual(["8px", "284px", "auto"]);
  });
});
