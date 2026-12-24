// @vitest-environment jsdom
// Closing a popover and a menu: a press anywhere else closes them, also when they stand in a dialog
// (which stops the press from going up to the page), and the focus is never left on nothing.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vite-plus/test";
import { Dialog, Menu, Popover } from "./index.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;
beforeEach(() => {
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

const get = <T extends HTMLElement>(sel: string) => document.querySelector<T>(sel);
const mousedown = (el: Element) =>
  act(async () => {
    el.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, cancelable: true }));
  });
const both = (
  <>
    <Popover className="pop" label="Level">
      {() => <button className="inside">Inside</button>}
    </Popover>
    <Menu ariaLabel="More" triggerClassName="menu" trigger="More" items={[]} />
    <p className="elsewhere">Elsewhere</p>
  </>
);

describe("a popover and a menu", () => {
  for (const [where, el] of [
    ["on a page", both],
    ["in a dialog", <Dialog title="Sheet" onClose={() => {}} children={both} />],
  ] as const)
    it(`close when something else is pressed, ${where}`, async () => {
      await act(async () => root.render(el));
      for (const button of [".pop", ".menu"]) {
        await act(async () => get(button)!.click());
        expect(get(button)!.getAttribute("aria-expanded"), button).toBe("true");
        await mousedown(get(".elsewhere")!);
        expect(get(button)!.getAttribute("aria-expanded"), button).toBe("false");
      }
      // A press inside is not elsewhere.
      await act(async () => get(".pop")!.click());
      await mousedown(get(".inside")!);
      expect(get(".pop")!.getAttribute("aria-expanded")).toBe("true");
    });

  it("a popover closed with Escape gives the focus back to its button", async () => {
    await act(async () => root.render(both));
    await act(async () => get(".pop")!.click());
    get(".inside")!.focus();
    await act(async () => {
      get(".inside")!.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }),
      );
    });
    expect(get(".inside")).toBeNull();
    expect(document.activeElement).toBe(get(".pop"));
  });
});
