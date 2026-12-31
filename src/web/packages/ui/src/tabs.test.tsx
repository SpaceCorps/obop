// @vitest-environment jsdom
// A tab strip that does not fit (Customize in German): the selected tab is shown without hiding
// more of the strip than it must, and a mouse wheel scrolls the strip.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { Segmented, Tabs } from "./primitives.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

// jsdom has no layout: a strip 1000 px wide whose four tabs take 300 px each.
const STRIP = 1000;
const TAB = 300;
const scrolled = new WeakMap<Element, number>();
const sizes = {
  scrollLeft: {
    get(this: Element) {
      return scrolled.get(this) ?? 0;
    },
    set(this: Element, v: number) {
      scrolled.set(this, Math.max(0, Math.min(v, 4 * TAB - STRIP)));
    },
  },
  scrollWidth: { get: () => 4 * TAB },
  clientWidth: { get: () => STRIP },
};

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  for (const [name, d] of Object.entries(sizes))
    Object.defineProperty(HTMLElement.prototype, name, { configurable: true, ...d });
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (
    this: HTMLElement,
  ) {
    const strip = this.classList.contains("tabs");
    const at = strip
      ? 0
      : [...this.parentElement!.children].indexOf(this) * TAB - this.parentElement!.scrollLeft;
    const width = strip ? STRIP : TAB;
    return { left: at, right: at + width, width } as DOMRect;
  });
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  for (const name of Object.keys(sizes))
    delete (HTMLElement.prototype as unknown as Record<string, unknown>)[name];
  vi.restoreAllMocks();
});

it("tracks the selected segment across different label widths and clears an unknown choice", async () => {
  const options = [
    { value: "you", label: "You" },
    { value: "agent", label: "An AI agent" },
  ];
  const select = (value: string) =>
    act(async () =>
      root.render(<Segmented label="View" options={options} value={value} onChange={() => {}} />),
    );
  await select("you");
  const row = container.querySelector<HTMLElement>(".switcher")!;
  const buttons = row.querySelectorAll("button");
  Object.defineProperties(buttons[0]!, { offsetLeft: { value: 2 }, offsetWidth: { value: 54 } });
  Object.defineProperties(buttons[1]!, { offsetLeft: { value: 58 }, offsetWidth: { value: 112 } });
  await select("agent");
  expect(row.hasAttribute("data-indicator")).toBe(true);
  expect(row.style.getPropertyValue("--choice-x")).toBe("58px");
  expect(row.style.getPropertyValue("--choice-width")).toBe("112px");
  await select("you");
  expect(row.style.getPropertyValue("--choice-x")).toBe("2px");
  expect(row.style.getPropertyValue("--choice-width")).toBe("54px");
  await select("unavailable");
  expect(row.hasAttribute("data-indicator")).toBe(false);
  expect(buttons[0]!.tabIndex).toBe(0);
});

const TABS = ["a", "b", "c", "d"].map((id) => ({ id, label: id.toUpperCase() }));
const show = (value: string) =>
  act(async () =>
    root.render(<Tabs label="Parts" tabs={TABS} value={value} onChange={() => {}} idPrefix="t" />),
  );
const strip = () => container.querySelector<HTMLElement>(".tabs")!;

describe("a tab strip that does not fit", () => {
  it("leaves a selected tab that is in full view where it is", async () => {
    await show("c");
    expect(strip().scrollLeft).toBe(0);
  });

  it("scrolls a hidden selected tab into view", async () => {
    await show("d");
    expect(strip().scrollLeft).toBe(4 * TAB - STRIP);
  });

  it("is scrolled by a mouse wheel, which the page then does not get", async () => {
    await show("a");
    const down = new WheelEvent("wheel", { deltaY: 120, bubbles: true, cancelable: true });
    strip().dispatchEvent(down);
    expect(strip().scrollLeft).toBe(120);
    expect(down.defaultPrevented).toBe(true);
    // At its end the wheel goes on to scroll the page.
    strip().scrollLeft = 4 * TAB - STRIP;
    const more = new WheelEvent("wheel", { deltaY: 120, bubbles: true, cancelable: true });
    strip().dispatchEvent(more);
    expect(more.defaultPrevented).toBe(false);
  });
});
