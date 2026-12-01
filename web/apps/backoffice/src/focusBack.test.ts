// @vitest-environment jsdom
// R16: focus goes back to what opened a dialog, also when the opener is disabled while the dialog's
// work runs or is drawn again as a new element.
import { afterEach, expect, it } from "vite-plus/test";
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
  // The opener lives in a frame. Its page is closed (the frame is removed) before the tries again
  // are due: they end with the page instead of running against a document that is gone (the
  // timer that once fired after a test environment was torn down: "document is not defined").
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
