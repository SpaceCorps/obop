// @vitest-environment jsdom
// A record names the records of its own kind that stand under it (U154): an article its sub-articles,
// a folder its sub-folders, an employee the people who report to them.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { ModuleMeta } from "./api.ts";
import { DataProvider } from "./data.tsx";
import { RelatedChips } from "./RelatedChips.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const knowledge = {
  id: "knowledge",
  name: "Knowledge",
  models: [
    {
      name: "knowledge_article",
      description: "",
      plural: "Articles",
      fields: [
        { name: "parent_id", kind: "ref", to: "knowledge_article", class: "none", description: "" },
      ],
      actions: [],
    },
  ],
} as unknown as ModuleMeta;

it("counts the records under this one, of its own kind", async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  vi.stubGlobal(
    "fetch",
    vi.fn(async () =>
      Response.json({
        value: { rows: [], total: 3, groups: [{ key: {}, count: 3, measures: {} }] },
        denied: [],
      }),
    ),
  );
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () =>
    root.render(
      <DataProvider
        token="t"
        modules={[knowledge]}
        apps={[]}
        notify={() => {}}
        confirm={async () => true}
        linkFor={() => "#/knowledge/knowledge_article"}
      >
        <RelatedChips model={knowledge.models[0]!} id="a1" />
      </DataProvider>,
    ),
  );
  await act(async () => new Promise((r) => setTimeout(r, 0)));
  const link = container.querySelector("a.smartbtn");
  expect(link?.querySelector(".smart-name")?.textContent).toBe("Articles");
  expect(link?.querySelector(".smart-n")?.textContent).toBe("3");
  await act(async () => root.unmount());
  vi.unstubAllGlobals();
});
