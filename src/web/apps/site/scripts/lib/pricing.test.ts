import { describe, expect, test } from "vite-plus/test";
import { servers, additions, example } from "../../data/pricing.ts";
import { LOCALES, messages } from "../../i18n/index.ts";
import { pricingMirror } from "./mirror.ts";

describe("monthly estimates", () => {
  test("Team server prices, monthly credits and one-time packs", () => {
    const choices = servers(messages.en);
    expect(choices.map((s) => [s.name, s.credits, ...s.offers.map((o) => o.price)])).toEqual([
      ["Team S", 10, "€29", "€169"],
      ["Team M", 30, "€79", "€309"],
      ["Team L", 90, "€199", "€599"],
      ["Team XL", 180, "€349", "€1199"],
      ["Team XXL", 350, "€699", "€2399"],
    ]);
    expect(choices.map((s) => s.offers.map((o) => [o.vcpu, o.ram]))).toEqual([
      [
        [1, "1 GB"],
        [2, "8 GB"],
      ],
      [
        [2, "2 GB"],
        [4, "16 GB"],
      ],
      [
        [4, "8 GB"],
        [8, "32 GB"],
      ],
      [
        [8, "16 GB"],
        [16, "64 GB"],
      ],
      [
        [16, "32 GB"],
        [32, "128 GB"],
      ],
    ]);
    expect(choices.map((s) => s.team)).toEqual([5, 15, 50, 100, 200]);
    expect(choices.map((s) => s.visitors)).toEqual([5000, 20000, 100000, 250000, 500000]);
    expect(messages.en.pricing.note).toContain("50 GB costs €10 per month");
    expect(choices[1]?.name).toBe(example.name);
    expect(additions.map((a) => [a.credits, a.usd, a.discount])).toEqual([
      [10, 10, 0],
      [25, 24, 4],
      [50, 45, 10],
      [100, 85, 15],
      [250, 210, 16],
      [500, 400, 20],
    ]);
  });
  for (const locale of LOCALES)
    test(locale, () => {
      const p = messages[locale].pricing;
      const md = pricingMirror(messages[locale]);
      const prices = servers(messages[locale]);
      for (const text of [
        p.serverTitle,
        p.vmGuide,
        p.onPrem,
        p.onPremBody,
        `[${p.onPremCta}](https://calendar.app.google/CDzAfkLyurVYpe6R6)`,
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
        p.hostedLead,
        p.note,
      ])
        expect(md).toContain(text);
      expect(md.indexOf(p.selfHostTitle)).toBeLessThan(md.indexOf(p.hosted));
      expect(md.indexOf(p.ownAI)).toBeLessThan(md.indexOf(p.hosted));
      expect(md).not.toContain("$0");
      expect(md).toContain("/docs/assistant/");
      expect(md.indexOf(p.plannedBadge)).toBeLessThan(md.indexOf(prices[0]!.offers[0].price));
      for (const s of prices) {
        expect(md).toContain(s.name);
        expect(md).toContain(s.traffic);
        expect(md).toContain(s.credits + " " + p.tokens);
        for (const offer of s.offers) {
          expect(md).toContain(offer.label + " · " + offer.price + p.plans[1]!.period);
          expect(md).toContain(`${offer.perPerson} · ${offer.vcpu} vCPU · ${offer.ram} RAM`);
        }
        expect(md).toContain(s.storage + " NVMe");
      }
      for (const a of additions) expect(md).toContain("$" + a.usd + " (" + p.oneTime + ")");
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
