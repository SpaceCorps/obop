// A board is not one column per record (U138): a ref column without cards shows only when there are
// few such records, and the field grouped by is not the record's own name.
import { describe, expect, it } from "vite-plus/test";
import type { FieldMeta, ModelMeta } from "../api.ts";
import { domainOf, type Lookup } from "../query.ts";
import { kanbanField } from "./KanbanView.tsx";

const f = (name: string, extra: Partial<FieldMeta> = {}): FieldMeta => ({
  name,
  kind: "text",
  description: "",
  class: "none",
  personal_data: false,
  required: false,
  ...extra,
});
const model = (title: string, fields: FieldMeta[]) =>
  ({ name: "m", description: "", fields, actions: [], ui: { title } }) as unknown as ModelMeta;
const lookup = (count: number): Lookup => ({
  refText: (_, id) => id,
  refIds: () => Array.from({ length: count }, (_, i) => `t${String(i).padStart(3, "0")}`),
});
const stage = f("stage_id", { kind: "ref", to: "stage" });

describe("the columns of a board", () => {
  it("shows the records without a card only when there are few", () => {
    expect(domainOf(stage, ["t001"], lookup(3))).toEqual(["t000", "t001", "t002"]);
    expect(domainOf(stage, ["t005", "t001"], lookup(100))).toEqual(["t001", "t005"]);
  });

  it("is not grouped by the record's own name, unless the person chose it", () => {
    const stock = model("{product_id} @ {location_id}", [
      f("product_id", { kind: "ref", to: "product" }),
      f("location_id", { kind: "ref", to: "location" }),
    ]);
    expect(kanbanField(stock.fields, undefined, stock)?.name).toBe("location_id");
    expect(kanbanField(stock.fields, "product_id", stock)?.name).toBe("product_id");
    const vendor = model("{party_id}", [
      f("party_id", { kind: "ref", to: "party" }),
      f("active", { kind: "bool" }),
    ]);
    expect(kanbanField(vendor.fields, undefined, vendor)?.name).toBe("active");
  });
});
