// The VAT codes that hold "Compute from ledger" back: those that feed a box and name no tax,
// unless they are switched off (the server leaves those out, vat.rs).
import { describe, expect, it } from "vite-plus/test";
import type { Row } from "../../api.ts";
import { untaxedCodes } from "./VatReturn.tsx";

const code = (name: string, extra: Record<string, unknown> = {}): Row => ({
  id: `c-${name}`,
  code: name,
  base_box_id: "b05",
  ...extra,
});

describe("untaxedCodes", () => {
  it("names the codes that feed a box and have no tax, in order", () => {
    const codes = [
      code("MP2"),
      code("IT", { base_box_id: "", vat_box_id: "b10" }),
      code("S25", { tax_id: "t1" }),
      code("NONE", { base_box_id: "" }),
    ];
    expect(untaxedCodes(codes)).toEqual(["IT", "MP2"]);
  });

  it("leaves out a code that is switched off, not one that says nothing about it", () => {
    const codes = [code("MP3", { active: false }), code("MP1", { active: true }), code("MF")];
    expect(untaxedCodes(codes)).toEqual(["MF", "MP1"]);
  });
});
