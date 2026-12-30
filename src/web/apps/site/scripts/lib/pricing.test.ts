import { describe, expect, test } from "vite-plus/test";
import { servers, additions, example } from "../../data/pricing.ts";
import { LOCALES, messages } from "../../i18n/index.ts";
import { pricingMirror } from "./mirror.ts";

describe("monthly estimates", () => {
  test("six server sizes and four optional subscriptions", () => {
    const choices = servers(messages.en);
    expect(choices.map((s) => s.price)).toEqual(["€29", "€59", "€89", "€139", "€269", "€679"]);
    expect(choices.map((s) => s.tokens)).toEqual([5, 10, 20, 30, 60, 150]);
    expect(choices.map((s) => s.team)).toEqual([5, 15, 25, 50, 100, 300]);
    expect(choices.map((s) => s.visitors)).toEqual([5000, 20000, 50000, 100000, 250000, 500000]);
    expect(choices.map((s) => s.perPerson)).toEqual([
      "€5.80",
      "€3.93",
      "€3.56",
      "€2.78",
      "€2.69",
      "€2.26",
    ]);
    expect(choices.findIndex((s) => s.team >= example.team && s.visitors >= example.visitors)).toBe(
      1,
    );
    expect(additions.map((a) => [a.usd, a.tokens])).toEqual([
      [20, 20],
      [50, 50],
      [200, 200],
      [500, 500],
    ]);
  });
  for (const locale of LOCALES)
    test(locale, () => {
      const p = messages[locale].pricing;
      const md = pricingMirror(messages[locale]);
      const prices = servers(messages[locale]);
      for (const text of [
        p.serverTitle,
        p.aiTitle,
        p.basis,
        p.usage,
        p.enterprise,
        p.custom,
        p.plannedBadge,
        p.selfHostTitle,
        p.ownAI,
        p.ownBody,
        p.ownGuide,
        p.hosted,
        p.note,
      ])
        expect(md).toContain(text);
      expect(md.indexOf(p.selfHostTitle)).toBeLessThan(md.indexOf(p.hosted));
      expect(md.indexOf(p.ownAI)).toBeLessThan(md.indexOf(p.hosted));
      expect(md).not.toContain("$0");
      expect(md).toContain("/docs/assistant/");
      expect(md.indexOf(p.plannedBadge)).toBeLessThan(md.indexOf(prices[0]!.price));
      for (const s of prices) {
        expect(md).toContain(s.perPerson);
        expect(md).toContain(s.traffic);
        expect(md).toContain(s.tokens + " " + p.tokens + " · " + s.price + p.plans[1]!.period);
        expect(md).toContain(s.storage + " NVMe");
      }
      for (const a of additions) expect(md).toContain("$" + a.usd + p.plans[1]!.period);
      expect(md).not.toMatch(
        /sliplane|haiku|sonnet|US\$|aiCapUsd|ai allowance|buy now|subscribe now/i,
      );
      if (locale !== "en")
        for (const k of ["serverTitle", "aiTitle", "guidance", "lead", "custom"] as const)
          expect(p[k]).not.toBe(messages.en.pricing[k]);
    });
});

// Nothing keeps or purges the data of a suspended instance for any period, so no page may promise
// a number of days of retention (audit SGN10). The pricing page names no span of days at all: the
// AI allowance is "a month" there, as everywhere.
describe("the pricing page promises no number of days of retention", () => {
  const UNITS =
    "days?|weeks?|months?|years?|Tage[ns]?|Wochen?|Monate?n?|Jahre?n?|jours?|semaines?|mois|ans?|années?|dni|dzie[ńn]|tygodni\\p{L}*|miesi\\p{L}+|lat|roku?|päivä\\p{L}*|viikko\\p{L}*|viikon\\p{L}*|kuukau\\p{L}*|vuo\\p{L}*|dagar|dag|veckor|vecka|månad\\p{L}*|år|días?|semanas?|mes(?:es)?|años?";
  // A price in front of "a month" ("€29 miesięcznie", "€29 kuukaudessa") is a price per period,
  // not a span of time: a number after a currency sign does not count.
  const SPAN = new RegExp(`(?<![€$\\d.,])\\d+\\s*(?:-\\s*)?(?:${UNITS})(?!\\p{L})`, "iu");

  const strings = (v: unknown): string[] =>
    typeof v === "string"
      ? [v]
      : Array.isArray(v)
        ? v.flatMap(strings)
        : v && typeof v === "object"
          ? Object.values(v).flatMap(strings)
          : [];

  test("the rule can fail", () => {
    expect(SPAN.test("Data is kept for 30 days")).toBe(true);
    expect(SPAN.test("Daten bleiben 30 Tage erhalten")).toBe(true);
    expect(SPAN.test("Dane są przechowywane przez 30 dni")).toBe(true);
    expect(SPAN.test("Up to 3 instances. 50 GB NVMe storage included")).toBe(false);
    expect(SPAN.test("własny serwer od €129 miesięcznie")).toBe(false);
    expect(SPAN.test("palvelin alkaen €29 kuukaudessa")).toBe(false);
  });

  for (const locale of LOCALES) {
    test(`${locale}: no string names a span of days`, () => {
      const all = [...strings(messages[locale].pricing)];
      for (const s of all)
        expect(SPAN.test(s), `${locale}: "${s}" names a span of days`).toBe(false);
    });
  }
});
