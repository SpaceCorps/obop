// @vitest-environment jsdom
// Composer: files come in by the picker and by dropping them, leave by their own button, and a
// card without `attach` takes none.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { Composer } from "./composer.tsx";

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

const file = new File(["x"], "invoice.pdf");
const attach = () => ({
  label: "Attach files",
  removeLabel: (name: string) => `Remove ${name}`,
  onAdd: vi.fn(),
  onRemove: vi.fn(),
});
const drop = () => {
  const event = new Event("drop", { bubbles: true, cancelable: true });
  Object.defineProperty(event, "dataTransfer", { value: { files: [file], types: ["Files"] } });
  act(() => void container.querySelector("form")!.dispatchEvent(event));
  return event;
};

describe("Composer", () => {
  it("hands over dropped files and removes one by its button", () => {
    const a = attach();
    act(() =>
      root.render(
        <Composer actions={null} attach={a} files={[{ id: "1", name: "a.pdf", state: "ready" }]}>
          <textarea />
        </Composer>,
      ),
    );
    expect(drop().defaultPrevented).toBe(true);
    expect(a.onAdd).toHaveBeenCalledWith([file]);
    act(() => container.querySelector<HTMLButtonElement>('[aria-label="Remove a.pdf"]')!.click());
    expect(a.onRemove).toHaveBeenCalledWith("1");
  });

  it("takes no files while attaching is off", () => {
    const a = { ...attach(), disabled: true };
    act(() =>
      root.render(
        <Composer actions={null} attach={a}>
          <textarea />
        </Composer>,
      ),
    );
    expect(drop().defaultPrevented).toBe(false);
    expect(a.onAdd).not.toHaveBeenCalled();
    expect(
      container.querySelector<HTMLButtonElement>('[aria-label="Attach files"]')!.disabled,
    ).toBe(true);
  });
});
