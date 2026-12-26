import { describe, expect, it } from "vite-plus/test";
import type { Reply } from "../api.ts";
import { healthOf } from "./data.ts";

describe("the answer of module.not_loaded", () => {
  it("is the list, empty when nothing is missing", () => {
    expect(healthOf({ kind: "ok", value: { not_loaded: [] }, denied: [] })).toEqual({
      kind: "ok",
      rows: [],
    });
    const row = { id: "a", name: "A", version: "1.0.0", reason: "it needs the module b" };
    expect(healthOf({ kind: "ok", value: { not_loaded: [row] }, denied: [] })).toEqual({
      kind: "ok",
      rows: [row],
    });
  });

  it("is never read as healthy when no list came", () => {
    const replies: Reply[] = [
      { kind: "ok", value: null, denied: [] },
      { kind: "ok", value: {}, denied: [] },
      { kind: "approval", planId: "p" },
      { kind: "error", status: 404, message: "not found" },
    ];
    for (const reply of replies) expect(healthOf(reply).kind).toBe("error");
  });
});
