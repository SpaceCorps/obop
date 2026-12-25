// @vitest-environment jsdom
// CopyButton: what it takes to the clipboard, what it says, and that a refusal is said too.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { CopyButton } from "./extras.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;
let writeText: ReturnType<typeof vi.fn<(text: string) => Promise<void>>>;
beforeEach(() => {
  vi.useFakeTimers();
  writeText = vi.fn(async () => {});
  Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.useRealTimers();
});
const button = () => container.querySelector("button")!;
const status = () => container.querySelector("[role=status]")!.textContent;
const press = () => act(async () => button().click());

describe("CopyButton", () => {
  it("copies the text and says so in its own words, for a moment", async () => {
    act(() => root.render(<CopyButton text={"One line\n\n| a | b |"} />));
    expect(button().textContent).toBe("Copy");
    expect(status()).toBe("");
    await press();
    expect(writeText).toHaveBeenCalledWith("One line\n\n| a | b |");
    expect(button().textContent).toBe("Copied");
    // A reader hears it from a region that was in the page before.
    expect(status()).toBe("Copied to the clipboard");
    act(() => void vi.advanceTimersByTime(2000));
    expect(button().textContent).toBe("Copy");
  });

  it("says when the browser does not let it, and can be pressed again", async () => {
    writeText.mockRejectedValueOnce(new Error("refused"));
    act(() => root.render(<CopyButton text="x" label="Copy the address" />));
    expect(button().textContent).toBe("Copy the address");
    await press();
    expect(button().textContent).toBe("Could not copy");
    expect(button().dataset.said).toBe("failed");
    await press();
    expect(button().textContent).toBe("Copied");
  });
});
