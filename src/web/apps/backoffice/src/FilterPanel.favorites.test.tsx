// @vitest-environment jsdom
// Saving a search says so, and says where it is kept (U110).
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import { DataProvider } from "./data.tsx";
import { FilterPanel } from "./FilterPanel.tsx";
import { emptyState } from "./query.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  localStorage.clear();
  container = document.body.appendChild(document.createElement("div"));
  root = createRoot(container);
});
afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
});

describe("saving a search", () => {
  it("says it was saved, and that it stays in this browser", async () => {
    const said: string[] = [];
    await act(async () => {
      root.render(
        <DataProvider
          token="t"
          modules={[]}
          apps={[]}
          notify={(text) => said.push(text)}
          confirm={async () => true}
          linkFor={() => null}
        >
          <FilterPanel
            model="lead"
            fields={[]}
            state={emptyState()}
            view="list"
            setState={() => {}}
            applyFavorite={() => {}}
          />
        </DataProvider>,
      );
    });
    const input = container.querySelector<HTMLInputElement>(".fp-save input")!;
    const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    await act(async () => {
      set.call(input, "Klara by customer");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () =>
      container.querySelector<HTMLButtonElement>(".fp-save button[type=submit]")!.click(),
    );
    expect(said).toEqual(["Search “Klara by customer” saved"]);
    expect(container.textContent).toContain("Saved searches are kept in this browser.");
  });
});
