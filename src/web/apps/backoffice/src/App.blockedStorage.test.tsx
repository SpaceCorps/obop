// @vitest-environment jsdom
// In a browser that blocks storage the session is kept until reload: what runs outside the shell, such
// as a late answer (`useLateAnswer`), finds the person who is signed in, and after a sign-out nobody.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";
import { App } from "./App.tsx";
import { read } from "./sessionGuard.ts";

vi.mock("./SignIn.tsx", () => ({
  SignIn: (p: { onDone: (token: string, user: string) => void }) =>
    ["ann", "bob"].map((name) => (
      <button key={name} className={name} onClick={() => p.onDone(`token of ${name}`, name)} />
    )),
}));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

it("knows who is signed in, and nobody after a sign-out", async () => {
  vi.useFakeTimers();
  vi.spyOn(globalThis, "sessionStorage", "get").mockImplementation(() => {
    throw new DOMException("denied", "SecurityError");
  });
  vi.stubGlobal("fetch", async (url: string) => {
    const meta = String(url).includes("/api/meta");
    return Response.json(meta ? { modules: [] } : { value: { value: "{}" } });
  });
  const container = document.body.appendChild(document.createElement("div"));
  const root = createRoot(container);
  const settle = () => act(async () => void (await vi.advanceTimersByTimeAsync(50)));
  const press = async (el: HTMLElement | null | undefined) => {
    act(() => el!.click());
    await settle();
  };
  act(() => root.render(<App />));
  await settle();
  for (const name of ["ann", "bob"]) {
    await press(container.querySelector<HTMLElement>(`.${name}`));
    expect([read("obop-token"), read("obop-user")]).toEqual([`token of ${name}`, name]);
    await press(container.querySelector<HTMLElement>("button.avatar-btn"));
    const items = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')];
    await press(items.find((x) => x.textContent === "Sign out"));
    expect([read("obop-token"), read("obop-user")]).toEqual(["", ""]);
  }
  act(() => root.unmount());
  container.remove();
});
