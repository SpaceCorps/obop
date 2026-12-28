import { describe, expect, it } from "vite-plus/test";
import { suggestName } from "./accountNames.ts";

describe("a username made from what was typed (U034)", () => {
  it("keeps what fits and joins the words", () => {
    expect(suggestName("Lea Neumann", "en", ".")).toBe("lea.neumann");
    expect(suggestName("  Zoë O'Brien  ", "en", ".")).toBe("zoe.o.brien");
    expect(suggestName("Łukasz Ørsted", "en", ".")).toBe("lukasz.orsted");
  });
  it("writes the German letters out in German, and drops the dots elsewhere", () => {
    expect(suggestName("Jürgen Weiß", "de", ".")).toBe("juergen.weiss");
    expect(suggestName("Jürgen Weiß", "de-CH", ".")).toBe("juergen.weiss");
    expect(suggestName("Jürgen Weiß", "fi", ".")).toBe("jurgen.weiss");
  });
  it("starts and ends with a letter or a digit, within the length", () => {
    expect(suggestName("--x--", "en", "-")).toBe("x");
    expect(suggestName("ops@night", "en", "-")).toBe("ops-night");
    expect(suggestName("Ωmega", "en", "-")).toBe("mega");
    expect(suggestName("!!!", "en", "-")).toBe("");
    expect(suggestName("a".repeat(60), "en", "-", 48)).toBe("a".repeat(48));
  });
});
