// The week grid adds up every entry of the week, not only the first page the server sends.
import { describe, expect, it, vi } from "vite-plus/test";
import { search } from "../api.ts";
import { weekRows } from "./GridView.tsx";

vi.mock("../api.ts", async (original) => ({
  ...(await original<typeof import("../api.ts")>()),
  search: vi.fn(),
}));

const page = (n: number, total: number) => ({
  rows: Array.from({ length: n }, (_, i) => ({ id: `e${i}` })),
  total,
  denied: [],
});

describe("the entries of a week", () => {
  it("are all read before they are added up", async () => {
    vi.mocked(search)
      .mockResolvedValueOnce(page(5000, 6250))
      .mockResolvedValueOnce(page(1250, 6250));
    const r = await weekRows("t", "timesheets_entry", []);
    expect("rows" in r && r.rows.length).toBe(6250);
    expect(vi.mocked(search).mock.calls[1]![2]).toMatchObject({ offset: 5000 });
  });

  it("are not added up when a page cannot be read", async () => {
    vi.mocked(search)
      .mockResolvedValueOnce(page(5000, 6250))
      .mockResolvedValueOnce({ error: "offline", status: 0 });
    expect(await weekRows("t", "timesheets_entry", [])).toMatchObject({ error: "offline" });
  });
});
