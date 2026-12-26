// @vitest-environment jsdom
// What the trips of the back office add up (only trips that count, docs/spec/mobile.md 5.5), and
// that the whole route of a long trip is read.
import { describe, expect, it, vi } from "vite-plus/test";
import { search, type ModelMeta } from "../../api.ts";
import { summable } from "../../presentation.ts";
import { allPoints } from "./TripReview.tsx";
import { forSearch } from "./TripsPage.tsx";

vi.mock("../../api.ts", async (original) => ({
  ...(await original<typeof import("../../api.ts")>()),
  search: vi.fn(),
}));

const distance = {
  name: "distance_m",
  kind: "decimal",
  description: "",
  class: "internal",
  personal_data: false,
  required: false,
  ui: { display: "km_from_m" },
};
const model = { name: "mileage_trip", fields: [distance], ui: {} } as unknown as ModelMeta;
const added = (m: ModelMeta) => summable(m.fields[0]!, m);

describe("trip totals", () => {
  it("adds no kilometres while trips that do not count are in the search", () => {
    expect(added(forSearch(model, { facets: [], group: [] }))).toBe(false);
    const open = { op: "is" as const, f: "state", v: ["confirmed", "rejected"] };
    expect(added(forSearch(model, { facets: [open], group: [] }))).toBe(false);
  });

  it("adds them among the confirmed trips, by the month they were confirmed in", () => {
    const confirmed = { op: "is" as const, f: "state", v: ["confirmed"] };
    const shown = forSearch(model, { facets: [confirmed], group: [] });
    expect(added(shown)).toBe(true);
    expect(shown.ui?.report).toEqual({ rows: "confirmed_at", measure: "distance_m" });
  });
});

describe("the route of a long trip", () => {
  const page = (from: number, to: number) => ({
    rows: Array.from({ length: to - from + 1 }, (_, i) => ({ id: `p${from + i}`, seq: from + i })),
    total: to - from + 1,
    denied: [],
  });

  it("is read past the first 5,000 points", async () => {
    vi.mocked(search).mockResolvedValueOnce(page(1, 5000)).mockResolvedValueOnce(page(5001, 7200));
    const r = await allPoints("t", "trip");
    expect([r.rows.length, r.whole]).toEqual([7200, true]);
    expect(vi.mocked(search).mock.calls[1]![2]).toMatchObject({
      filter: [{ field: "trip" }, { field: "seq", op: "gt", value: 5000 }],
    });
  });

  it("says when a page could not be read", async () => {
    vi.mocked(search)
      .mockResolvedValueOnce(page(1, 5000))
      .mockResolvedValueOnce({ error: "offline" } as never);
    const r = await allPoints("t", "trip");
    expect([r.rows.length, r.whole]).toEqual([5000, false]);
  });
});
