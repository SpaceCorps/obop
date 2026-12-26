// An order whose components are not the ones its bill of materials gives for its number of units
// says so; a finished order is not compared.
import { describe, expect, it, vi } from "vite-plus/test";
import { search } from "../../api.ts";
import { needsOf } from "./Components.tsx";

vi.mock("../../api.ts", async (original) => ({
  ...(await original<typeof import("../../api.ts")>()),
  search: vi.fn(),
}));

const page = (rows: Record<string, unknown>[]) => ({ rows, total: rows.length, denied: [] });
const answers: Record<string, ReturnType<typeof page>> = {
  manufacturing_order_line: page([{ id: "l1", component_id: "leg", quantity: 4 }]),
  manufacturing_bom: page([{ id: "b1", quantity: 1 }]),
  manufacturing_bom_line: page([{ id: "bl1", component_id: "leg", quantity: 4 }]),
};
vi.mocked(search).mockImplementation(async (_token, model) => answers[model]! as never);

const order = { id: "mo1", bom_id: "b1", quantity: 10, state: "confirmed" };

describe("the components of an order", () => {
  it("are compared with the bill of materials for the number of units", async () => {
    const read = await needsOf("t", false, order);
    expect(read?.differs).toEqual([{ component: "leg", used: 4, planned: 40 }]);
  });

  it("are not compared once the order is done", async () => {
    const read = await needsOf("t", false, { ...order, state: "done" });
    expect(read?.differs).toEqual([]);
  });
});
