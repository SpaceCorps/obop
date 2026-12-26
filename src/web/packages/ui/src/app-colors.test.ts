import { describe, expect, it } from "vite-plus/test";
import { appColor, appIconName } from "./app-colors.ts";
import { contrast } from "./colors.ts";

describe("the Equipment tile", () => {
  it("has a glyph of its own, not the generic one", () => {
    expect(appIconName("equipment", "Equipment")).toBe("equipment");
  });

  it("has a colour of its own that keeps the white glyph above 3:1", () => {
    const colour = appColor("equipment", "Equipment");
    expect(contrast("#ffffff", colour)).toBeGreaterThan(3);
    for (const other of ["inventory", "fleet", "hr", "subscriptions", "purchase"])
      expect(colour, other).not.toBe(appColor(other));
  });
});
