import { readFileSync } from "node:fs";
import { describe, expect, it } from "vite-plus/test";

// Nothing keeps or purges the data of a suspended instance for any period: no job deletes it, and
// the service is not stopped when the subscription ends (docs/DEPLOY.md, "Hosted plans, Stripe and
// the llmproxy"; D110, audit SGN10). So no text of the sign-up app, in any of its seven languages,
// may promise a number of days of retention. The one number of days the app may state is the period
// of the AI allowance (30 days), and only in a message about the allowance.
const LANGS = ["en", "de", "fr", "pl", "fi", "sv", "es"];

const catalogue = (lang: string): Record<string, string> =>
  JSON.parse(readFileSync(new URL(`../locales/${lang}/messages.json`, import.meta.url), "utf8"));

/** A unit of time in each of the seven languages, as a whole word. */
const UNITS = [
  "days?",
  "weeks?",
  "months?",
  "years?",
  "Tage[ns]?",
  "Wochen?",
  "Monate?n?",
  "Jahre?n?",
  "jours?",
  "semaines?",
  "mois",
  "ans?",
  "années?",
  "dni",
  "dzie[ńn]",
  "tygodni\\p{L}*",
  "miesi\\p{L}+",
  "lat",
  "roku?",
  "päivä\\p{L}*",
  "viikko\\p{L}*",
  "viikon\\p{L}*",
  "kuukau\\p{L}*",
  "vuo\\p{L}*",
  "dagar",
  "dag",
  "veckor",
  "vecka",
  "månad\\p{L}*",
  "år",
  "días?",
  "semanas?",
  "mes(?:es)?",
  "años?",
];
/**
 * A number in front of a unit of time: "30 days", "30-day", "{count} Tage". A placeholder of money
 * ("{price} a month", "{price} miesięcznie") is a price per period, not a span of time.
 */
const NUMBER = "\\d+|\\{(?!(?:price|cap|used|tokens|amount)\\})\\w+\\}";
const SPAN = new RegExp(`(?:${NUMBER})\\s*(?:-\\s*)?(?:${UNITS.join("|")})(?!\\p{L})`, "iu");

describe("no text of the sign-up app promises a number of days of retention", () => {
  it("the rule can fail: it catches the old sentence in every language", () => {
    for (const old of [
      "The subscription ended. The data is kept for 30 days.",
      "Das Abonnement ist beendet. Die Daten bleiben 30 Tage erhalten.",
      "L'abonnement est terminé. Les données sont conservées 30 jours.",
      "Subskrypcja wygasła. Dane są przechowywane przez 30 dni.",
      "Tilaus on päättynyt. Tiedot säilytetään 30 päivää.",
      "Prenumerationen har avslutats. Uppgifterna sparas i 30 dagar.",
      "La suscripción ha terminado. Los datos se conservan 30 días.",
      "The data is kept for {days} days.",
      "Data is kept for 3 months.",
    ])
      expect(SPAN.test(old), old).toBe(true);
    // And it leaves alone what the app says today.
    for (const fine of [
      "3 to 30 characters. It becomes part of the address.",
      "{minutes}m {seconds}s",
      "Too many attempts. Try again in a minute.",
      "The subscription ended. The data is kept. How long is not decided yet.",
    ])
      expect(SPAN.test(fine), fine).toBe(false);
  });

  for (const lang of LANGS) {
    it(`${lang}: a number of days appears only in a message about the AI allowance`, () => {
      for (const [id, text] of Object.entries(catalogue(lang))) {
        for (const s of [id, text])
          if (SPAN.test(s))
            expect(
              id,
              `${lang}: "${s}" names a number of days. Only the period of the AI allowance may; ` +
                "nothing keeps or deletes a suspended instance's data for any period (audit SGN10)",
            ).toMatch(/allowance/i);
      }
    });
  }

  it("says the data is kept and that how long is not decided, in every language", () => {
    const id = "The subscription ended. The data is kept. How long is not decided yet.";
    for (const lang of LANGS) {
      const cat = catalogue(lang);
      expect(cat[id], lang).toBeTruthy();
      // The old sentence is gone from every catalogue, not left beside the new one.
      expect(
        Object.keys(cat).some((k) => /kept for \d+ days/.test(k)),
        lang,
      ).toBe(false);
    }
  });
});
