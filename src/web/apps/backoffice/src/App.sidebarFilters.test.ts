// The quick searches of a one-list app's sidebar (U092): the generated "Open" does not stand beside
// the package's own filters on the status, where it only repeats their sum or reads differently.
import { describe, expect, it } from "vite-plus/test";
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
