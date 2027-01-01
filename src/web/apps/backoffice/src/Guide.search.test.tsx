// @vitest-environment jsdom
// "/" puts the cursor in the Guide's search, but not while a dialog is open: the box lies behind it.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it } from "vite-plus/test";
import { Guide } from "./Guide.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const slash = (from: Element) =>
  act(async () => {
    from.dispatchEvent(new KeyboardEvent("keydown", { key: "/", bubbles: true, cancelable: true }));
  });

describe('the Guide\'s "/" shortcut', () => {
  it("reaches the search box only with no dialog open", async () => {
    const outer = document.createElement("div");
    document.body.append(outer);
    const root = createRoot(outer);
    await act(async () => {
      root.render(<Guide anchor="" goAnchor={() => {}} notify={() => {}} />);
    });
    const dialog = document.createElement("div");
    dialog.className = "overlay";
    dialog.innerHTML = "<button>In the dialog</button>";
    document.body.append(dialog);
    const held = dialog.querySelector("button")!;
    held.focus();
    await slash(held);
    expect(document.activeElement).toBe(held);
    dialog.remove();
    await slash(document.body);
    expect(document.activeElement?.tagName).toBe("INPUT");
    act(() => root.unmount());
    outer.remove();
  });
});
