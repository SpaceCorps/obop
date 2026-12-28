// @vitest-environment jsdom
// The top bar is three columns (U051): the launcher, menu and brand; the search box, which stands at
// the same place whatever the name beside it; and the tray with approvals, the assistant and the
// account menu.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import { TopBar } from "./Chrome.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

vi.mock("./ai/AiEntry.tsx", async (orig) => ({
  ...((await orig()) as object),
  AiEntry: () => <button type="button" className="ai-entry" aria-label="AI assistant" />,
  useAiStatus: () => [null, () => {}, true, ""],
}));
vi.mock("./approvals/usePlanCount.ts", async (orig) => ({
  ...((await orig()) as object),
  usePlanCount: () => ({ waiting: 2 }),
  showsApprovals: () => true,
}));

let container: HTMLDivElement;
let root: Root;

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});
afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  delete (HTMLElement.prototype as { scrollWidth?: number }).scrollWidth;
  delete (HTMLElement.prototype as { clientWidth?: number }).clientWidth;
});

const none = () => {};

describe("the top bar", () => {
  it("has the brand, the search box and the tray, with approvals and AI in the tray", async () => {
    await act(async () =>
      root.render(
        <TopBar
          apps={[]}
          current={{ id: "base", name: "Contacts", color: "#444" } as never}
          email="ann@example.test"
          menuOpen={false}
          hasMenu
          onMenu={none}
          onLauncher={none}
          onPalette={none}
          onSignOut={none}
          onTheme={none}
          onBrand={none}
          onSecurity={none}
          token="t"
        />,
      ),
    );
    const bar = container.querySelector("header.topbar")!;
    expect([...bar.children].map((c) => c.className)).toEqual([
      "topbar-start",
      "searchpill",
      "systray",
    ]);
    expect(bar.querySelector(".topbar-start .menu-btn")).toBeTruthy();
    expect(bar.querySelector(".topbar-start a.brand")).toBeTruthy();
    const tray = bar.querySelector(".systray")!;
    expect(tray.querySelector("a.appr-entry")).toBeTruthy();
    expect(tray.querySelector("button.ai-entry")).toBeTruthy();
    expect(tray.querySelector("button.avatar-btn")).toBeTruthy();
  });

  it("makes a name the bar would cut smaller, at any width", async () => {
    // jsdom measures nothing: a word 106 px long in a box of 100 px.
    Object.defineProperty(HTMLElement.prototype, "scrollWidth", {
      configurable: true,
      get: () => 106,
    });
    Object.defineProperty(HTMLElement.prototype, "clientWidth", {
      configurable: true,
      get: () => 100,
    });
    await act(async () =>
      root.render(
        <TopBar
          apps={[]}
          current={{ id: "appointments", name: "Appointments", color: "#444" } as never}
          email="ann@example.test"
          menuOpen={false}
          hasMenu={false}
          onMenu={none}
          onLauncher={none}
          onPalette={none}
          onSignOut={none}
          onTheme={none}
          onBrand={none}
          onSecurity={none}
          token="t"
        />,
      ),
    );
    expect(container.querySelector(".brand-app")!.className).toBe("brand-app tight");
  });
});
