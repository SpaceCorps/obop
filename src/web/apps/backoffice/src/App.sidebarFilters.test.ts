// The quick searches of a one-list app's sidebar (U092): the generated "Open" does not stand beside
// the package's own filters on the status, where it only repeats their sum or reads differently.
import { afterEach, describe, expect, it } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { ModuleMeta } from "./api.ts";
import { sidebarFilters } from "./App.tsx";

const model = (where: string[]) =>
  ({
    name: "equipment_item",
    description: "",
    ui: { filter: where.map((w, i) => ({ label: `Filter ${i}`, where: w })) },
    fields: [
      {
        name: "state",
        kind: "select",
        options: ["in_stock", "handed_out", "retired"],
        // Coloured as a package colours them: a neutral "retired" says the item is over.
        ui: { tones: { in_stock: "ok", handed_out: "info", retired: "neutral" } },
        governed: true,
        class: "none",
        description: "",
      },
      { name: "kind", kind: "select", options: ["tool", "laptop"], class: "none", description: "" },
    ],
    actions: [
      {
        id: "equipment_item.hand_out",
        name: "hand_out",
        field: "state",
        from: "in_stock",
        to: "handed_out",
      },
      {
        id: "equipment_item.retire",
        name: "retire",
        field: "state",
        from: "handed_out",
        to: "retired",
      },
    ],
  }) as unknown as ModuleMeta["models"][number];

const labels = (where: string[]) => sidebarFilters(model(where), "klara").map((q) => q.label);

describe("the generated Open filter of a sidebar", () => {
  it("is left out beside a saved filter on the status", () => {
    expect(labels(["state = handed_out"])).toEqual(["Filter 0"]);
    expect(labels(["state != retired"])).toEqual(["Filter 0"]);
  });

  it("stays where no saved filter looks at the status", () => {
    expect(labels([])).toEqual(["Open"]);
    expect(labels(["kind = laptop"])).toEqual(["Filter 0", "Open"]);
  });
});

describe("a sidebar in another language (U077, U069)", () => {
  afterEach(async () => {
    provideCatalogue("en", {});
    await setLanguage("en");
  });

  it("leaves out the generated filter that the package saves under the same English name", async () => {
    provideCatalogue("de", { "filter\u0004Overdue": "Überfällig" });
    await setLanguage("de");
    const m = model([]);
    const withDue = {
      ...m,
      ui: {
        filter: [{ label: "Overdue", where: "due_on < today", labels: { de: "Überfällig" } }],
      },
      fields: [...m.fields, { name: "due_on", kind: "date", class: "none", description: "" }],
    } as unknown as ModuleMeta["models"][number];
    expect(sidebarFilters(withDue, "klara").map((q) => q.label)).toEqual([
      "Überfällig",
      "Open",
      "Due on: This month",
    ]);
  });
});

describe("the sidebar's This month (U076)", () => {
  it("names the date it looks at, as the filter panel does", () => {
    const m = model([]);
    const dated = {
      ...m,
      fields: [...m.fields, { name: "started_on", kind: "date", class: "none", description: "" }],
    } as unknown as ModuleMeta["models"][number];
    expect(sidebarFilters(dated, "klara").map((q) => q.label)).toEqual([
      "Open",
      "Started on: This month",
    ]);
  });
});
