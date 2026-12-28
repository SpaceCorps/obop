// @vitest-environment jsdom
// Closing a popover and a menu: a press anywhere else closes them, also when they stand in a dialog
// (which stops the press from going up to the page), and the focus is never left on nothing.
import { act, useRef, useState } from "react";
import { flushSync } from "react-dom";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vite-plus/test";
import { useDismiss } from "./hooks.ts";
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

  it("a menu of choices ticks the chosen one and opens on it, and a disabled trigger opens nothing", async () => {
    const picked: string[] = [];
    const menu = (disabled: boolean) => (
      <Menu
        ariaLabel="Model"
        triggerClassName="menu"
        trigger="Model"
        disabled={disabled}
        items={["a", "b", "c"].map((x) => ({
          label: x,
          checked: x === "b",
          onSelect: () => picked.push(x),
        }))}
      />
    );
    await act(async () => root.render(menu(false)));
    await act(async () => get(".menu")!.click());
    const items = [...document.querySelectorAll<HTMLElement>('[role="menuitemradio"]')];
    expect(items.map((i) => i.getAttribute("aria-checked"))).toEqual(["false", "true", "false"]);
    expect(document.activeElement).toBe(items[1]);
    // The arrows move among them as among other entries.
    await act(async () => {
      items[1]!.dispatchEvent(
        new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true }),
      );
    });
    expect(document.activeElement).toBe(items[2]);
    await act(async () => items[2]!.click());
    expect(picked).toEqual(["c"]);
    expect(get('[role="menu"]')).toBeNull();
    // Open, then disabled: the list goes away, and the trigger opens nothing.
    await act(async () => get(".menu")!.click());
    await act(async () => root.render(menu(true)));
    expect(get('[role="menu"]')).toBeNull();
    expect((get(".menu") as HTMLButtonElement).disabled).toBe(true);
  });

  it("a dialog leaves Escape to what says it takes it, and closes once it is gone", async () => {
    let closed = 0;
    const dialog = (owns: boolean) => (
      <Dialog title="Sheet" onClose={() => closed++}>
        <form data-owns-escape={owns || undefined}>
          <input className="inside" />
        </form>
      </Dialog>
    );
    const escape = () =>
      act(async () => {
        get(".inside")!.dispatchEvent(
          new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }),
        );
      });
    await act(async () => root.render(dialog(true)));
    await escape();
    expect(closed).toBe(0);
    await act(async () => root.render(dialog(false)));
    await escape();
    expect(closed).toBe(1);
  });

  it("Escape closes a popup in a dialog that was drawn again, and not the dialog with it", async () => {
    let closed = 0;
    function Popup() {
      const [open, setOpen] = useState(false);
      const ref = useRef<HTMLDivElement>(null);
      // A browser lets React draw between two listeners of one key press, so a listener that runs
      // after this one finds the popup closed already: flushSync stands for that here.
      useDismiss(ref, open, () => flushSync(() => setOpen(false)));
      return (
        <div ref={ref}>
          <button
            className="inside"
            aria-haspopup="menu"
            aria-expanded={open}
            onClick={() => setOpen(true)}
          >
            More
          </button>
        </div>
      );
    }
    // A new `onClose` with each drawing, as a parent that re-renders gives.
    const drawn = (n: number) => (
      <Dialog title={`Sheet ${n}`} onClose={() => closed++}>
        <Popup />
      </Dialog>
    );
    await act(async () => root.render(drawn(1)));
    await act(async () => get(".inside")!.click());
    await act(async () => root.render(drawn(2)));
    const escape = () =>
      act(async () => {
        get(".inside")!.dispatchEvent(
          new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }),
        );
      });
    await escape();
    expect(get(".inside")!.getAttribute("aria-expanded")).toBe("false");
    expect(closed).toBe(0);
    await escape();
    expect(closed).toBe(1);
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
