// @vitest-environment jsdom
// A link to People (the palette, the set-up card) brings the whole head line of the section into
// view, the New person button included, not the heading alone (U037).
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { revealHeading } from "./Customize.tsx";

let scrolled: Element[];

beforeEach(() => {
  vi.useFakeTimers();
  scrolled = [];
  HTMLElement.prototype.scrollIntoView = function (this: HTMLElement) {
    scrolled.push(this);
  };
  // Every element is drawn far below the top of the panel.
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
    return { top: this.classList.contains("content") ? 100 : 700 } as DOMRect;
  });
});
afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
  delete (HTMLElement.prototype as { scrollIntoView?: unknown }).scrollIntoView;
  document.body.innerHTML = "";
});

describe("revealing a section of Customize", () => {
  it("scrolls the head line of People, so its button stays in view", () => {
    document.body.innerHTML =
      '<div class="content"><div class="people-head"><h3>People</h3><button>New person</button></div></div>';
    const stop = revealHeading("People");
    vi.advanceTimersByTime(60);
    expect(scrolled[0]?.className).toBe("people-head");
    stop();
  });

  it("scrolls the heading of a section without such a line", () => {
    document.body.innerHTML = '<div class="content"><section><h3>Devices</h3></section></div>';
    const stop = revealHeading("Devices");
    vi.advanceTimersByTime(60);
    expect(scrolled[0]?.tagName).toBe("H3");
    stop();
  });
});
