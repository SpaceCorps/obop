// @vitest-environment jsdom
// The sidebar (App.tsx SideNav): the link of the page already shown fires no hashchange, so a click
// on it asks the server again (U149).
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { SideNav } from "./App.tsx";
import { DataProvider, useData } from "./data.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let mutations = 0;
function Probe() {
  mutations = useData().mutations;
  return null;
}

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  location.hash = "#/documents/document";
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
  vi.stubGlobal("fetch", vi.fn());
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
});

const click = (text: string) =>
  act(async () =>
    [...container.querySelectorAll("a")].find((a) => a.textContent === text)!.click(),
  );

describe("the sidebar", () => {
  it("asks the server again for the address already shown, not for another one", async () => {
    await act(async () => {
      root.render(
        <DataProvider
          token="t"
          modules={[]}
          apps={[]}
          notify={() => {}}
          confirm={async () => true}
          linkFor={() => null}
        >
          <Probe />
          <SideNav model="document">
            <a href="#/documents/document">Documents</a>
            <a href="#/documents/folder">Folders</a>
          </SideNav>
        </DataProvider>,
      );
    });
    await click("Folders");
    expect(mutations).toBe(0);
    location.hash = "#/documents/document";
    await click("Documents");
    expect(mutations).toBe(1);
  });
});
