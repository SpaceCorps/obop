import { readFileSync } from "node:fs";
import { describe, expect, it } from "vite-plus/test";
import {
  NAME_MAX,
  RESERVED,
  SLUG_MAX,
  SLUG_MIN,
  checkName,
  slugOf,
  suggestedName,
  type NameProblem,
} from "./names.ts";

// The rule for an instance name is written twice: here and in the platform crate
// (`crates/kernel/obop-platform/src/names.rs`). Both are held to the same cases, so what the
// sign-up page shows under the field is what the server will make of it (D110, audit SGN9).
type Case = { name: string; slug?: string; error?: NameProblem };
const fixtures = JSON.parse(
  readFileSync(new URL("./names.fixtures.json", import.meta.url), "utf8"),
) as { reserved: string[]; cases: Case[] };

describe("the instance name rule", () => {
  it("has the same limits and the same reserved names as the server", () => {
    expect([SLUG_MIN, SLUG_MAX, NAME_MAX]).toEqual([3, 30, 80]);
    expect([...RESERVED]).toEqual(fixtures.reserved);
  });

  it("gives every shared case the address, or the reason, that the server gives it", () => {
    expect(fixtures.cases.length).toBeGreaterThanOrEqual(12);
    for (const c of fixtures.cases) {
      const got = checkName(c.name);
      if (c.slug !== undefined)
        expect(got, JSON.stringify(c.name)).toEqual({ ok: true, slug: c.slug });
      else expect(got, JSON.stringify(c.name)).toEqual({ ok: false, problem: c.error });
    }
  });

  it("folds accents instead of turning them into hyphens", () => {
    expect(slugOf("Müller GmbH")).toEqual({ ok: true, slug: "muller-gmbh" });
    expect(slugOf("Åkerblom")).toEqual({ ok: true, slug: "akerblom" });
    expect(slugOf("Łódź")).toEqual({ ok: true, slug: "lodz" });
    // Three umlauts are three letters, not three hyphens that vanish.
    expect(slugOf("ÄÖÜ")).toEqual({ ok: true, slug: "aou" });
  });

  it("refuses a script it cannot write in an address, and says so", () => {
    for (const name of ["日本語の会社", "Москва", "Αθήνα", "acme 🚀 trading"])
      expect(checkName(name), name).toEqual({ ok: false, problem: "characters" });
  });

  it("counts the name in characters, not in the 16-bit units of JavaScript", () => {
    // 80 characters are allowed whatever the address becomes; the 81st is not.
    expect(checkName(`a${" ".repeat(77)}bc`)).toEqual({ ok: true, slug: "a-bc" });
    expect(checkName(`a${" ".repeat(78)}bc`)).toEqual({ ok: false, problem: "too_long" });
    // An astral character is one character: 80 of them are refused for what they are (they are
    // not letters), 81 for their number.
    expect(checkName("😀".repeat(80))).toEqual({ ok: false, problem: "characters" });
    expect(checkName("😀".repeat(81))).toEqual({ ok: false, problem: "too_long" });
  });

  it("reads white space the way the server does", () => {
    // A no-break space and an ideographic space are spaces; the byte order mark is not.
    expect(slugOf("acme\u00a0trading")).toEqual({ ok: true, slug: "acme-trading" });
    expect(slugOf("\u3000acme\u3000trading\u3000")).toEqual({ ok: true, slug: "acme-trading" });
    expect(slugOf("acme\ufefftrading")).toEqual({ ok: false, problem: "characters" });
  });

  it("keeps a reserved name for the operator, but only when it is the whole address", () => {
    expect(checkName("Status")).toEqual({ ok: false, problem: "reserved" });
    expect(checkName("status page")).toEqual({ ok: true, slug: "status-page" });
    // `slugOf` alone does not know the list: an instance that exists keeps its address.
    expect(slugOf("www")).toEqual({ ok: true, slug: "www" });
  });
});

describe("suggested instance names", () => {
  it.each([
    ["pavel@mail.north-star.co.uk", "North Star"],
    ["ada@ACME.se", "Acme"],
    ["ada.lovelace+work@gmail.com", "Ada Studio"],
    ["pavel42@outlook.com", "Pavel Studio"],
    ["a@api.dev", "Api Studio"],
    ["user@it.se", "It Studio"],
    ["person@abcdefghijklmnopqrstuvwxyz123456789.com", "Abcdefghijklmnopqrstuvwxyz1234"],
  ])("suggests a valid editable name for %s", (email, expected) => {
    expect(suggestedName(email)).toBe(expected);
    expect(checkName(expected).ok).toBe(true);
  });

  it("leaves the field empty without a usable name", () => {
    for (const address of ["", "no-domain", "123@gmail.com", "ada@xn--r8jz45g.jp"])
      expect(suggestedName(address)).toBe("");
  });
});
