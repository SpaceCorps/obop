// @vitest-environment jsdom
// A model of names and amounts alone has nothing to group by: the panel offers the sort and no
// Group by heading (U140).
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { FieldMeta } from "./api.ts";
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
});

const field = (name: string, kind: FieldMeta["kind"]): FieldMeta => ({
  name,
  description: name,
  class: "none",
  personal_data: false,
  kind,
  required: false,
});

async function panel(fields: FieldMeta[], view = "list") {
  await act(async () =>
    root.render(
      <DataProvider
        token="t"
        modules={[]}
        apps={[]}
        notify={() => {}}
        confirm={async () => true}
        linkFor={() => null}
      >
        <FilterPanel
          model="product"
          fields={fields}
          state={emptyState()}
          view={view}
          setState={() => {}}
          applyFavorite={() => {}}
        />
      </DataProvider>,
    ),
  );
}
const headings = () => [...container.querySelectorAll("h4")].map((h) => h.textContent);

describe("a model with nothing to group by", () => {
  it("has no Group by heading and no sentence, and still sorts", async () => {
    await panel([field("name", "text"), field("list_price_minor", "money")]);
    expect(headings()).toEqual(["Filters", "Sort by", "Favorites"]);
    expect(container.textContent).not.toContain("model");
    expect(container.querySelector("select")).not.toBeNull();
  });

  it("has no such section at all where nothing can be sorted either", async () => {
    await panel([field("name", "text")], "graph");
    expect(headings()).toEqual(["Filters", "Favorites"]);
  });

  it("keeps Group by for a model with a choice to group by", async () => {
    await panel([field("name", "text"), field("state", "select")]);
    expect(headings()).toEqual(["Filters", "Group by", "Sort by", "Favorites"]);
  });
});
