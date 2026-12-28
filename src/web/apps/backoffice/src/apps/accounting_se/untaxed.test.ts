// The VAT codes that hold "Compute from ledger" back: those that feed a box and name no tax,
// unless they are switched off (the server leaves those out, vat.rs).
import { describe, expect, it } from "vite-plus/test";
import type { Row } from "../../api.ts";
import { unfinishedCodes, untaxedCodes } from "./VatReturn.tsx";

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
    expect(untaxedCodes(codes).map((c) => c.code)).toEqual(["IT", "MP2"]);
  });

  it("leaves out a code that is switched off, not one that says nothing about it", () => {
    const codes = [code("MP3", { active: false }), code("MP1", { active: true }), code("MF")];
    expect(untaxedCodes(codes).map((c) => c.code)).toEqual(["MF", "MP1"]);
  });
});

describe("unfinishedCodes", () => {
  it("names the taxed codes without a VAT account or side, or without a base side", () => {
    const codes = [
      code("A", { tax_id: "t1", base_side: "credit", vat_box_id: "b10", vat_side: "credit" }),
      code("B", { tax_id: "t2", base_side: "credit", vat_box_id: "b10", vat_account_id: "a1" }),
      code("C", { tax_id: "t3", active: false }),
      code("D", {}),
    ];
    const { vat, base } = unfinishedCodes(codes);
    expect(vat.map((c) => c.code)).toEqual(["A", "B"]);
    // Each opens at what it lacks: A has no account, B has no side.
    expect(vat.map((c) => c.field)).toEqual(["vat_account_id", "vat_side"]);
    expect(base.map((c) => c.code)).toEqual(["C"]);
  });
});
