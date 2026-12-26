// Money grouped by the field that tells its currency (journal entries by journal): that field is
// named once, for the graph, the pivot and the board alike.
import { expect, it, vi } from "vite-plus/test";

const asked: string[][] = [];
vi.mock("./api.ts", async (original) => ({
  ...(await original<object>()),
  aggregate: async (_t: string, _m: string, q: { group_by: { field: string }[] }) => {
    asked.push(q.group_by.map((g) => g.field));
    const key = (journal: string, state: string) =>
      Object.fromEntries(
        q.group_by.map((g) => [g.field, g.field === "journal_id" ? journal : state]),
      );
    return {
      total: 3,
      groups: [
        { key: key("j1", "draft"), count: 2, measures: {} },
        { key: key("j2", "posted"), count: 1, measures: {} },
      ],
    };
  },
}));
const { fetchReport } = await import("./useAggregate.ts");
const { boardGroups } = await import("./views/KanbanView.tsx");

const measure = {
  field: { name: "total_debit", kind: "money" },
  op: "sum",
} as never;
const dim = (name: string) => ({ field: { name, kind: "ref" } }) as never;

it("asks for the split field once when it is a dimension", async () => {
  for (const dims of [[dim("journal_id")], [dim("journal_id"), dim("state")]]) {
    asked.length = 0;
    const r = await fetchReport("t", {
      model: "accounting_move",
      filter: [],
      dims,
      measure,
      split: "journal_id",
    });
    expect(asked).toEqual([dims.length === 1 ? ["journal_id"] : ["journal_id", "state"]]);
    if ("error" in r) throw new Error(r.error);
    expect(r.groups.map((g) => [g.key.journal_id, g.split])).toEqual([
      ["j1", "j1"],
      ["j2", "j2"],
    ]);
    expect(r.splitValues).toEqual(["j1", "j2"]);
  }
});

it("adds the currency field to a board's groups only when it is not the column", () => {
  const field = (name: string) => ({ name, kind: "ref" }) as never;
  expect(boardGroups(field("journal_id"), "journal_id")).toEqual([{ field: "journal_id" }]);
  expect(boardGroups(field("state"), "journal_id")).toEqual([
    { field: "state" },
    { field: "journal_id" },
  ]);
  expect(boardGroups(field("state"), undefined)).toEqual([{ field: "state" }]);
});
