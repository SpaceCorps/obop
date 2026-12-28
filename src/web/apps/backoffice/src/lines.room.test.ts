// A lines table with little room, as on a tablet: a column that only repeats a product's name goes
// first, so that the names are read whole, and the two 44 px row buttons of a touch screen have
// their room.
import { describe, expect, it } from "vite-plus/test";
import type { FieldMeta } from "./api.ts";
import { echoColumns, fitColumns } from "./lines.ts";

const f = (name: string, kind: FieldMeta["kind"], more: Partial<FieldMeta> = {}): FieldMeta => ({
  name,
  description: "",
  class: "none",
  personal_data: false,
  kind,
  required: false,
  ...more,
});
const cols = [
  f("product_id", "ref", { to: "product", required: true }),
  f("description", "text", { fill_from: "product_id.name" }),
  f("quantity", "number", { required: true }),
  f("received_quantity", "number"),
  f("unit_price", "money", { required: true }),
  f("amount", "money", { computed: true }),
];
const names = (fs: Iterable<FieldMeta>) => [...fs].map((x) => x.name);
const nameOf = (_: string, id: string) => ({ p1: "Oak Board", p2: "Oak Dining Table" })[id] ?? id;

describe("echoColumns", () => {
  it("finds a description that only repeats the product's name on every line", () => {
    const rows = [
      { product_id: "p1", description: "Oak Board" },
      { product_id: "p2", description: "" },
    ];
    expect(names(echoColumns(cols, rows, nameOf))).toEqual(["description"]);
    expect(names(echoColumns(cols, [], nameOf))).toEqual(["description"]);
  });

  it("keeps a column that says something the product column does not", () => {
    const own = [{ product_id: "p1", description: "Oak Board, planed" }];
    expect(names(echoColumns(cols, own, nameOf))).toEqual([]);
    const free = [{ product_id: null, description: "Delivery" }];
    expect(names(echoColumns(cols, free, nameOf))).toEqual([]);
  });
});

describe("fitColumns with little room", () => {
  const echo = echoColumns(cols, [{ product_id: "p1", description: "Oak Board" }], nameOf);

  it("leaves the repeating column out first and keeps what was received", () => {
    const fit = fitColumns(cols, 726, { actions: 90, echo, touch: true });
    expect(names(fit.hidden)).toEqual(["description"]);
    expect(fit.fits).toBe(true);
  });

  it("keeps every column where the names have their room", () => {
    expect(fitColumns(cols, 1000, { actions: 90, echo, touch: true }).hidden).toEqual([]);
    expect(fitColumns(cols, 726, { actions: 90, touch: true }).hidden).toEqual([]);
  });

  it("counts the wider row buttons of a touch screen", () => {
    const narrow = [cols[0]!, cols[2]!, cols[4]!, cols[5]!];
    expect(fitColumns(narrow, 500).fits).toBe(true);
    expect(fitColumns(narrow, 500, { actions: 90 }).fits).toBe(false);
  });
});
