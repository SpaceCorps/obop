import { readFileSync } from "node:fs";
import { describe, expect, it } from "vite-plus/test";

// The AI allowance is an amount a month, and it starts again on the first: that is what the proxy
// does with the budget it is asked for (docs/DEPLOY.md, "The month of the allowance"). It was said
// three ways ("the next renewal", "per 30 days", "in this 30-day period"), so a person could not
// tell when it starts again (docs/ISSUES.md Z34). Every place that names the period is read here:
// this app, the assistant's panel in the back office, the assistant's own notice, the pricing page.
const LANGS = ["en", "de", "fr", "pl", "fi", "sv", "es"];

const src = (path: string) => readFileSync(new URL(`../../../../${path}`, import.meta.url), "utf8");

/** Another way to say the period, in the seven languages. */
const OTHERWISE =
  /\b30\b|renew|period|Zeitraum|Tage|erneuer|jours|période|renouvel|dni(?!\p{L})|okres|odnowi|päiv(?!änä)|jakso|uusiutu|dagar|förny|días|periodo/iu;

const about = (app: string, lang: string): string[] =>
  Object.entries(
    JSON.parse(src(`web/apps/${app}/locales/${lang}/messages.json`)) as Record<string, string>,
  )
    .filter(([id]) => /\ballowance\b/i.test(id))
    .map(([, text]) => text);

describe("the period of the AI allowance", () => {
  it("the rule can fail: it catches the old wordings", () => {
    for (const old of [
      "AI allowance: {amount} per 30 days",
      "{used} von {cap} KI-Kontingent in diesem 30-Tage-Zeitraum verbraucht",
      "It starts again at the next renewal",
      "Assistenten svarar igen när kvoten förnyas.",
      "Avustaja vastaa taas, kun kiintiö uusiutuu.",
    ])
      expect(OTHERWISE.test(old), old).toBe(true);
  });

  for (const lang of LANGS)
    it(`${lang}: is a month in the sign-up app and in the assistant's panel`, () => {
      const here = about("platform", lang);
      const panel = about("backoffice", lang);
      expect(here.length).toBeGreaterThan(3);
      expect(panel.length).toBeGreaterThan(3);
      for (const text of [...here, ...panel]) expect(text).not.toMatch(OTHERWISE);
    });

  it("is a month in the notice of the assistant and on the pricing page", () => {
    const notice = /pub fn allowance_notice\(\) -> String \{\s*"([^"]+)"/.exec(
      src("crates/kernel/obop-agent/src/llm.rs"),
    )![1]!;
    expect(notice).toContain("This month's AI allowance is used.");
    expect(notice).toContain("starts again on the first of the month");
    const page = src("web/apps/site/i18n/plans-words.ts")
      .split("\n")
      .filter((l) => /AI allowance(:| is)/.test(l));
    expect(page).toHaveLength(2);
    for (const line of [notice, ...page]) expect(line).not.toMatch(OTHERWISE);
  });
});
