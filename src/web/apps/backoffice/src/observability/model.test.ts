import { describe, expect, it } from "vite-plus/test";
import { delta, move, points, template, tile, widgets } from "./model.ts";

describe("saved observability tiles", () => {
  it("fills count gaps without manufacturing gauge readings", () => {
    const w = tile("Requests", "", "event", "Line", "minute");
    const r = { value: 2, previous: null, groups: [{ key: "60000", value: 2 }] };
    expect(points(w, r, 1, 120000).map((p) => p.value)).toEqual([0, 2, 0]);
    w.query.aggregate = "last";
    expect(points(w, r, 1, 120000)).toEqual(r.groups);
  });
  it("round trips templates and rejects malformed external boards", () => {
    for (const site of [true, false]) {
      const list = template(site);
      expect(widgets(JSON.parse(JSON.stringify(list)))).toEqual(list);
      expect(widgets([...list, { title: "broken" }])).toBeNull();
    }
  });
  it("moves a tile without mutating the saved layout", () => {
    const a = [1, 2, 3];
    expect(move(a, 0, 2)).toEqual([2, 3, 1]);
    expect(a).toEqual([1, 2, 3]);
  });
  it("does not claim a percentage when the baseline is missing or zero", () => {
    expect(delta({ previous: 0, value: 12, groups: [] })).toBe("");
    expect(delta({ previous: 4, value: 5, groups: [] })).toBe("+25%");
  });
});
