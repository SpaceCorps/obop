// @vitest-environment jsdom
// The Guide marks the section being read with an IntersectionObserver. A browser without one, and
// the test environment, must still draw the page: the Customize tests mount the Guide through a
// lazy import, and whether it is mounted inside a test's await window is a matter of timing, so
// the crash this holds against showed up on some runs only.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import { Guide } from "./Guide.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

afterEach(() => vi.unstubAllGlobals());

describe("the Guide without an IntersectionObserver", () => {
  it("is drawn, headings and all, and does not throw", async () => {
    vi.stubGlobal("IntersectionObserver", undefined);
    expect(typeof IntersectionObserver).toBe("undefined");
    // The effect looks for the scrolling `.content` around the page, as in the real layout.
    const outer = document.createElement("div");
    outer.className = "content";
    document.body.append(outer);
    const root = createRoot(outer);
    await act(async () => {
      root.render(<Guide anchor="" goAnchor={() => {}} notify={() => {}} />);
    });
    expect(outer.querySelectorAll("h3, h4").length).toBeGreaterThan(0);
    act(() => root.unmount());
    outer.remove();
  });
});
