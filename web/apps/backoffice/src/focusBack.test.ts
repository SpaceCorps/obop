// @vitest-environment jsdom
// R16: focus goes back to what opened a dialog, also when the opener is disabled while the dialog's
// work runs or is drawn again as a new element.
import { afterEach, expect, it, vi } from "vite-plus/test";
import { giveFocusBack } from "@obop/ui";

const wait = (ms: number) => new Promise((done) => setTimeout(done, ms));
afterEach(() => {
  document.body.innerHTML = "";
});

it("waits for a disabled opener and focuses it once it is usable again", async () => {
  const opener = document.createElement("button");
  opener.textContent = "Reject";
  opener.disabled = true;
  document.body.append(opener);
  giveFocusBack(opener);
  expect(document.activeElement).toBe(document.body);
  opener.disabled = false;
  await wait(350);
  expect(document.activeElement).toBe(opener);
});

it("focuses the element drawn in place of an opener that is gone", async () => {
  const old = document.createElement("button");
  old.textContent = "Reject";
  document.body.append(old);
  old.remove();
  const now = document.createElement("button");
  now.textContent = "Reject";
  document.body.append(now);
  giveFocusBack(old);
  expect(document.activeElement).toBe(now);
});

it("tries again on the opener's own page and stops when that page is closed", async () => {
  // The opener lives in a frame, whose window is a page of its own. The frame is removed before the
  // tries again are due, which closes that window and clears its timers. (Vitest's jsdom
  // environment is different: there the document's window is Node's global, and the tries still
  // run after teardown. The next test covers that case.)
  const frame = document.createElement("iframe");
  document.body.append(frame);
  const inner = frame.contentDocument!;
  const opener = inner.createElement("button");
  opener.textContent = "Reject";
  opener.disabled = true;
  inner.body.append(opener);
  let tries = 0;
  const focus = opener.focus.bind(opener);
  opener.focus = (o) => {
    tries++;
    focus(o);
  };
  giveFocusBack(opener);
  expect(tries).toBe(1);
  frame.remove();
  await wait(350);
  expect(tries).toBe(1);
});

it("tries again on the opener's page while it is open", async () => {
  const frame = document.createElement("iframe");
  document.body.append(frame);
  const inner = frame.contentDocument!;
  const opener = inner.createElement("button");
  opener.textContent = "Reject";
  opener.disabled = true;
  inner.body.append(opener);
  giveFocusBack(opener);
  expect(inner.activeElement).toBe(inner.body);
  opener.disabled = false;
  await wait(350);
  expect(inner.activeElement).toBe(opener);
});

it("tries again on the opener's document when the global document is gone", () => {
  // Vitest's jsdom teardown deletes the global `document`, while Node's timers keep running. A try
  // again that read the global then threw "document is not defined" after the test file had ended.
  // The tries read the opener's own document, so they run without the global.
  vi.useFakeTimers();
  const opener = document.createElement("button");
  opener.textContent = "Reject";
  opener.disabled = true;
  document.body.append(opener);
  const doc = opener.ownerDocument;
  const saved = Object.getOwnPropertyDescriptor(globalThis, "document")!;
  try {
    giveFocusBack(opener);
    expect(doc.activeElement).toBe(doc.body);
    opener.disabled = false;
    delete (globalThis as { document?: Document }).document;
    expect(typeof document).toBe("undefined");
    vi.advanceTimersByTime(350);
  } finally {
    Object.defineProperty(globalThis, "document", saved);
    vi.useRealTimers();
  }
  expect(document.activeElement).toBe(opener);
});
