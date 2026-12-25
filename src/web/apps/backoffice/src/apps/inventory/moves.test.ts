// Stock moves made from the supply screens: a refused move leaves no draft behind, and only the
// moves a document made are validated for it, with the day the goods arrived written on them.
import { describe, expect, it, vi } from "vite-plus/test";
import { search, type ModelMeta, type Reply } from "../../api.ts";
import { makeMove, settleMoves } from "./moves.ts";

const found = vi.hoisted(() => ({ rows: [] as Record<string, unknown>[] }));
vi.mock("../../api.ts", async (original) => ({
  ...(await original<typeof import("../../api.ts")>()),
  search: vi.fn(async () => ({ rows: found.rows, total: found.rows.length })),
}));

const meta = { actions: [{ id: "inventory_move.validate" }] } as unknown as ModelMeta;

const ok = (value: unknown): Reply => ({ kind: "ok", value, denied: [] });

/** The commands a screen ran; `inventory_move.validate` answers what the test says. */
function commands(validate: Reply) {
  const calls: [string, Record<string, unknown>][] = [];
  const run = async (id: string, body: object = {}): Promise<Reply> => {
    calls.push([id, body as Record<string, unknown>]);
    if (id === "inventory_move.create") return ok({ id: "m1" });
    if (id === "inventory_move.validate") return validate;
    return ok({});
  };
  return { calls, run };
}

describe("a move made from a screen", () => {
  it("is cancelled when its validation is refused, so a second try books nothing twice", async () => {
    const c = commands({ kind: "error", status: 400, message: "there is no stock" });
    const out = await makeMove(c.run, meta, { quantity: 1 });
    expect(out).toEqual({ kind: "error", message: "there is no stock" });
    expect(c.calls.map((x) => x[0])).toEqual([
      "inventory_move.create",
      "inventory_move.validate",
      "inventory_move.cancel",
    ]);
    expect(c.calls[2]![1]).toEqual({ id: "m1" });
  });

  it("stays a draft when the validation waits for approval", async () => {
    const c = commands({ kind: "approval", planId: "p1" });
    const out = await makeMove(c.run, meta, { quantity: 1 });
    expect(out.kind).toBe("draft");
    expect(c.calls.map((x) => x[0])).not.toContain("inventory_move.cancel");
  });
});

describe("the draft moves of a document", () => {
  it("are only its own receipts, and get the day the goods arrived", async () => {
    found.rows = [
      { id: "r1", kind: "receipt", quantity: 5, to_location_id: "dock" },
      { id: "w1", kind: "scrap", quantity: 2, from_location_id: "floor" },
      { id: "o1", quantity: 1, to_location_id: "dock" },
      { id: "u1", quantity: 1, from_location_id: "floor" },
      { id: "r2", kind: "receipt", quantity: 4, to_location_id: "dock", done_on: "2026-12-01" },
    ];
    const c = commands(ok({}));
    const out = await settleMoves(c.run, "t", meta, "PO-7", "receipt", "2026-12-20");
    expect(out).toEqual({ done: 3, waiting: 0, unread: false });
    expect(c.calls).toEqual([
      ["inventory_move.update", { id: "r1", done_on: "2026-12-20" }],
      ["inventory_move.validate", { id: "r1" }],
      ["inventory_move.update", { id: "o1", done_on: "2026-12-20" }],
      ["inventory_move.validate", { id: "o1" }],
      ["inventory_move.validate", { id: "r2" }],
    ]);
  });

  it("of production are its production moves", async () => {
    found.rows = [
      { id: "p1", kind: "production", quantity: 3, from_location_id: "floor" },
      { id: "w1", kind: "scrap", quantity: 2, from_location_id: "floor" },
    ];
    const c = commands(ok({}));
    const out = await settleMoves(c.run, "t", meta, "MO-2", "production");
    expect(out).toEqual({ done: 1, waiting: 0, unread: false });
    expect(c.calls).toEqual([["inventory_move.validate", { id: "p1" }]]);
  });

  it("says when the moves of the document could not be read", async () => {
    vi.mocked(search).mockResolvedValueOnce({ error: "offline", status: 0 });
    const c = commands(ok({}));
    const out = await settleMoves(c.run, "t", meta, "PO-7", "receipt");
    expect(out).toEqual({ done: 0, waiting: 0, unread: true });
    expect(c.calls).toEqual([]);
  });
});
