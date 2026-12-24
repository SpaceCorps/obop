import { readFileSync } from "node:fs";
import { describe, expect, test } from "vite-plus/test";
import { PLANS } from "../../data/plans.ts";
import { LOCALES, messages, type Locale } from "../../i18n/index.ts";
import { PLAN_WORDS } from "../../i18n/plans-words.ts";
import { pricingMirror } from "./mirror.ts";

// The hosted plans with an AI allowance are D110. They are PROPOSED: the owner has not decided the
// prices, the caps or the plans, nothing is offered and nothing is charged (docs/DECISIONS.md, D110
// and OR-22; docs/spec/hosted-ai.md). The pricing page therefore shows them in a section of their
// own, labelled as a proposal in the reader's language, and says nothing that reads as decided
// (audit SGN6). The text the guard reads is the text of the page: `m.pricing`, `PLAN_WORDS` and the
// Markdown mirror that `assemble.ts` makes of the same data.

const TITLE = "Proposed hosted plans (not decided, not offered)";

/** The words of the section in one language, as the page and its Markdown mirror show them. */
const words = (locale: Locale): string[] => {
  const w = PLAN_WORDS[locale];
  return [w.lead, w.note, ...Object.values(w.blurb), ...PLANS.flatMap((p) => w.features(p))];
};

/** What the lead and the note must say in each language, whatever else a translation changes. */
const SAYS: Record<Locale, { proposal: string; ifDecided: string; nothingYet: string }> = {
  en: {
    proposal: "This is a proposal, not an offer.",
    ifDecided: "If it is decided, you would sign up",
    nothingYet: "Nothing is decided, offered or charged today",
  },
  de: {
    proposal: "Das ist ein Vorschlag, kein Angebot.",
    ifDecided: "Wird er beschlossen, würden Sie",
    nothingYet: "Heute ist nichts beschlossen, es wird nichts angeboten und nichts berechnet",
  },
  fr: {
    proposal: "C'est une proposition, pas une offre.",
    ifDecided: "Si elle était adoptée, vous pourriez",
    nothingYet: "rien n'est décidé, rien n'est proposé à la vente et rien n'est facturé",
  },
  pl: {
    proposal: "To propozycja, a nie oferta.",
    ifDecided: "Gdyby została przyjęta, można by",
    nothingYet: "Dziś nic nie jest ustalone, oferowane ani naliczane",
  },
  fi: {
    proposal: "Tämä on ehdotus, ei tarjous.",
    ifDecided: "Jos se päätettäisiin toteuttaa, rekisteröityisit",
    nothingYet: "Tänään mitään ei ole päätetty, mitään ei tarjota eikä mitään laskuteta",
  },
  sv: {
    proposal: "Det här är ett förslag, inte ett erbjudande.",
    ifDecided: "Om det beslutas skulle du",
    nothingYet: "I dag är inget beslutat, inget erbjuds och inget debiteras",
  },
  es: {
    proposal: "Esto es una propuesta, no una oferta.",
    ifDecided: "Si se aprobara, te registrarías",
    nothingYet: "Hoy no hay nada decidido, no se ofrece nada y no se cobra nada",
  },
};

describe("the proposed hosted plans are labelled as a proposal in every language", () => {
  for (const locale of LOCALES) {
    test(locale, () => {
      const p = messages[locale].pricing;
      expect(p.proposedTitle, `${locale} proposedTitle`).toBeTruthy();
      expect(p.proposedBadge, `${locale} proposedBadge`).toBeTruthy();
      // The label of the dedicated servers says "planned"; this one says "proposal", so the two
      // sections cannot be mistaken for each other.
      expect(p.proposedBadge, `${locale}`).not.toBe(p.plannedBadge);
      if (locale === "en") expect(p.proposedTitle).toBe(TITLE);
      else {
        expect(p.proposedTitle, `${locale} proposedTitle is translated`).not.toBe(TITLE);
        expect(p.proposedBadge, `${locale} proposedBadge is translated`).not.toBe(
          messages.en.pricing.proposedBadge,
        );
      }
    });
  }

  test("the English label says not decided, not offered and not charged", () => {
    expect(messages.en.pricing.proposedBadge).toBe(
      "Proposal only. Not decided, not offered, not charged",
    );
  });
});

describe("the page and its Markdown mirror show the proposal with its label", () => {
  for (const locale of LOCALES) {
    test(locale, () => {
      const md = pricingMirror(messages[locale], locale);
      const p = messages[locale].pricing;
      const w = PLAN_WORDS[locale];
      expect(md).toContain(`## ${p.proposedTitle}`);
      expect(md).toContain(`*${p.proposedBadge}*`);
      // The title comes before the first proposed price: a reader never meets the price first.
      const at = md.indexOf(p.proposedTitle);
      for (const plan of PLANS) {
        const price = `${w.eur(plan.eur)}${w.period}`;
        expect(md, `${locale}: ${plan.name}`).toContain(`### ${plan.name}: ${price}`);
        expect(
          md.indexOf(`### ${plan.name}: ${price}`),
          `${locale}: ${plan.name} after label`,
        ).toBeGreaterThan(at);
      }
      for (const s of words(locale)) expect(md, `${locale}: ${s}`).toContain(s);
    });
  }

  test("the component takes the heading and the label from the messages", () => {
    const vue = readFileSync(
      new URL("../../.vitepress/theme/components/PricingPage.vue", import.meta.url),
      "utf8",
    );
    const section = vue.slice(vue.indexOf('<section class="ai-plans"'), vue.indexOf("</section>"));
    expect(section).toContain("m.pricing.proposedTitle");
    expect(section).toContain("m.pricing.proposedBadge");
    // The whole section is in the reader's language: nothing in it is marked English, and the words
    // are those of the page's language.
    expect(section).not.toContain("lang=");
    expect(vue).toContain("PLAN_WORDS[locale.value]");
    // The label comes before the first plan.
    expect(section.indexOf("m.pricing.proposedBadge")).toBeLessThan(section.indexOf("PLANS"));
    for (const w of Object.values(PLAN_WORDS)) expect(Object.keys(w)).not.toContain("title");
  });
});

// The section stood in English on all seven pages until 2026-12-24. A string that is missing in a
// language fails the type check; a string that was left in English, or a number that a translation
// got wrong, fails here.
describe("the words of the proposed plans are in the language of the page", () => {
  const numbers = (s: string) => (s.match(/\d+/g) ?? []).map(Number);

  for (const locale of LOCALES) {
    test(locale, () => {
      const w = PLAN_WORDS[locale];
      const en = PLAN_WORDS.en;
      expect(Object.keys(w.blurb)).toEqual(PLANS.map((p) => p.id));
      for (const p of PLANS) {
        const own = w.features(p);
        const source = en.features(p);
        expect(own.length, p.id).toBe(source.length);
        own.forEach((s, i) => {
          expect(numbers(s), `${p.id}: ${s}`).toEqual(numbers(source[i]!));
          // "1 instance" is the same in French.
          if (locale !== "en" && s !== "1 instance") expect(s, p.id).not.toBe(source[i]);
        });
        expect(own.join(" "), p.id).toContain(p.models.join(", "));
        if (locale !== "en") expect(w.blurb[p.id], p.id).not.toBe(en.blurb[p.id]);
      }
      if (locale !== "en") {
        expect(w.lead).not.toBe(en.lead);
        expect(w.note).not.toBe(en.note);
      }
      for (const s of words(locale)) expect(s.trim(), "an empty string").not.toBe("");
    });

    test(`${locale}: a price is written as on the cards of the planned servers`, () => {
      const cards = messages[locale].pricing.plans;
      expect(PLAN_WORDS[locale].eur(0)).toBe(cards[0]!.price);
      expect(PLAN_WORDS[locale].period).toBe(cards[1]!.period);
    });
  }
});

describe("nothing in the proposed section reads as decided, offered or free", () => {
  test("no word of a ratification or an offer", () => {
    for (const w of [
      ...words("en"),
      messages.en.pricing.proposedTitle,
      messages.en.pricing.proposedBadge,
    ])
      expect(w, w).not.toMatch(
        /ratif|approved by|\bdecided by\b|available (now|today)|sign up (now|today)|subscribe|buy now|order now|\bfree\b|\bbeta\b|launch/i,
      );
  });

  for (const locale of LOCALES) {
    test(`${locale}: the lead and the note say it is a proposal and that nothing is charged`, () => {
      const w = PLAN_WORDS[locale];
      const says = SAYS[locale];
      expect(w.lead.startsWith(says.proposal), w.lead).toBe(true);
      // What the lead promises is conditional: it says what you would do, never what you do.
      expect(w.lead).toContain(says.ifDecided);
      expect(w.note).toContain(says.nothingYet);
      // No word for "free", "beta" or "now" in any language, whatever the plan is.
      for (const s of words(locale))
        expect(s, s).not.toMatch(
          /\bfree\b|kostenlos|gratis|gratuit|bezpłatn|darmow|ilmai|kostnadsfri|\bb[eê]ta\b|\bjetzt\b|maintenant|\bteraz\b|\bnyt\b|\bahora\b/iu,
        );
    });
  }

  test("the English lead says what you would do, never what you do", () => {
    expect(PLAN_WORDS.en.lead).not.toMatch(/\byou (sign up|pay|get|choose)\b/i);
  });

  test("it does not claim a legal text or a tax rule that does not exist", () => {
    for (const w of LOCALES.flatMap(words))
      expect(w, w).not.toMatch(
        /terms of service|data processing agreement|\bDPA\b|\bAVV\b|GDPR|DSGVO|RGPD|RODO|privacy policy|VAT (is|are) (included|handled)/i,
      );
  });
});

// Nothing keeps or purges the data of a suspended instance for any period, so no page may promise
// a number of days of retention (audit SGN10). The one span of days the pricing page may name is
// the period of the AI allowance, and only in a string about the allowance.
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
    test(`${locale}: only a string about the AI allowance names a span of days`, () => {
      const all = [...strings(messages[locale].pricing), ...words(locale)];
      for (const s of all)
        if (SPAN.test(s))
          expect(
            s,
            `${locale}: "${s}" names a span of days; only the AI allowance's period may`,
          ).toMatch(/allowance|kontingent|quota|limit AI|kiintiö|kvot|cuota/i);
    });
  }
});
