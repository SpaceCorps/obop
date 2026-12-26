// The return is filed in whole kronor: the öre of a box are dropped, and box 49 is worked out from
// the whole boxes, not from the exact ledger amounts.
import { describe, expect, it } from "vite-plus/test";
import type { Row } from "../../api.ts";
import { box49, wholeKronor } from "./VatReturn.tsx";

const line = (box: string, kind: string, amount: number): Row => ({
  id: `l${box}-${amount}`,
  box_id: box,
  kind,
  amount,
});

describe("wholeKronor", () => {
  it("drops the öre toward zero, on both sides", () => {
    expect([0, 99, 100, 5090, 10090, -99, -5090].map(wholeKronor)).toEqual([
      0, 0, 100, 5000, 10000, 0, -5000,
    ]);
  });
});

describe("box49", () => {
  it("is the whole output boxes less the whole input boxes", () => {
    const lines = [
      line("b10", "output", 10090),
      line("b11", "output", 5090),
      line("b48", "input", 3010),
      line("b05", "base", 82777),
    ];
    expect(box49(lines)).toBe(10000 + 5000 - 3000);
  });
  it("adds the lines of one box before dropping the öre", () => {
    expect(box49([line("b10", "output", 60), line("b10", "output", 60)])).toBe(100);
  });
  it("is below zero when the input VAT is the larger", () => {
    expect(box49([line("b48", "input", 2599)])).toBe(-2500);
  });
});
