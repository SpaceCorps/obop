import { readFileSync } from "node:fs";
import { describe, expect, test } from "vite-plus/test";
import { PLANS } from "../../data/plans.ts";
import { LOCALES, type Locale } from "../../i18n/index.ts";
import { PLAN_WORDS } from "../../i18n/plans-words.ts";

// The Rust table is the source: the control plane charges and caps by it.
const rust = readFileSync(
  new URL("../../../../../crates/kernel/obop-platform/src/plans.rs", import.meta.url),
  "utf8",
);

function rustPlans() {
  const block = rust.slice(rust.indexOf("pub const PLANS"), rust.indexOf("pub fn plan("));
  return [...block.matchAll(/Plan \{([^}]*)\}/g)].map((m) => {
    const body = m[1]!;
    const num = (k: string) => Number(new RegExp(`${k}: (\\d+)`).exec(body)![1]);
    const models = [
      ...new RegExp("models: &\\[([^\\]]*)\\]").exec(body)![1]!.matchAll(/claude-([a-z]+)-/g),
    ].map((x) => x[1]![0]!.toUpperCase() + x[1]!.slice(1));
    return {
      id: /id: "(\w+)"/.exec(body)![1],
      eur: num("price_eur"),
      instances: num("instances"),
      aiCapUsd: num("ai_cap_usd"),
      approxTokensM: num("approx_tokens_m"),
      rpm: num("rpm"),
      models,
    };
  });
}

describe("the plans of the pricing page", () => {
  test("are the plans of the control plane", () => {
    const want = rustPlans();
    expect(want).toHaveLength(3);
    expect(PLANS.map(({ name: _name, ...p }) => p)).toEqual(want);
  });
});

// The control plane makes one subscription per instance, at the price of the plan that instance is
// on, with its own AI allowance; a plan's count is the most an account may hold (docs/DEPLOY.md,
// "Hosted plans, Stripe and the llmproxy"). A card must not read as three instances for the price
// (D110, audit SGN3, DOC6).
describe("what the cards say about instances", () => {
  interface Says {
    one: string;
    upTo: (n: number) => string;
    billedAlone: string;
    ownAllowance: string;
    cap: (usd: number) => string;
    each: string;
    depends: string;
  }
  const SAYS: Record<Locale, Says> = {
    en: {
      one: "1 instance",
      upTo: (n) => `Up to ${n} instances`,
      billedAlone: "billed on its own",
      ownAllowance: "its own AI allowance",
      cap: (usd) => `AI allowance: US$${usd} per 30 days`,
      each: "for each instance",
      depends: "depends on the model",
    },
    de: {
      one: "1 Instanz",
      upTo: (n) => `Bis zu ${n} Instanzen`,
      billedAlone: "einzeln abgerechnet",
      ownAllowance: "ein eigenes KI-Kontingent",
      cap: (usd) => `KI-Kontingent: ${usd} USD pro 30 Tage`,
      each: "für jede Instanz",
      depends: "hängt vom Modell ab",
    },
    fr: {
      one: "1 instance",
      upTo: (n) => `Jusqu'à ${n} instances`,
      billedAlone: "facturée séparément",
      ownAllowance: "son propre quota d'IA",
      cap: (usd) => `Quota d'IA : ${usd} USD par période de 30 jours`,
      each: "pour chaque instance",
      depends: "dépend du modèle",
    },
    pl: {
      one: "1 instancja",
      upTo: (n) => `Do ${n} instancji`,
      billedAlone: "rozliczana osobno",
      ownAllowance: "własny limit AI",
      cap: (usd) => `Limit AI: ${usd} USD na 30 dni`,
      each: "dla każdej instancji",
      depends: "zależy od modelu",
    },
    fi: {
      one: "1 instanssi",
      upTo: (n) => `Enintään ${n} instanssia`,
      billedAlone: "laskutetaan erikseen",
      ownAllowance: "oma tekoälykiintiönsä",
      cap: (usd) => `Tekoälykiintiö: ${usd} USD / 30 päivää`,
      each: "jokaiselle instanssille",
      depends: "riippuu mallista",
    },
    sv: {
      one: "1 instans",
      upTo: (n) => `Upp till ${n} instanser`,
      billedAlone: "faktureras för sig",
      ownAllowance: "en egen AI-kvot",
      cap: (usd) => `AI-kvot: ${usd} USD per 30 dagar`,
      each: "för varje instans",
      depends: "beror på modellen",
    },
    es: {
      one: "1 instancia",
      upTo: (n) => `Hasta ${n} instancias`,
      billedAlone: "se factura por separado",
      ownAllowance: "su propia cuota de IA",
      cap: (usd) => `Cuota de IA: ${usd} USD cada 30 días`,
      each: "para cada instancia",
      depends: "depende del modelo",
    },
  };

  for (const locale of LOCALES) {
    const w = PLAN_WORDS[locale];
    const says = SAYS[locale];

    test(`${locale}: a plan that holds more than one says each is billed on its own`, () => {
      for (const p of PLANS) {
        const first = w.features(p)[0]!;
        if (p.instances === 1) expect(first, p.id).toBe(says.one);
        else {
          expect(first, p.id).toContain(says.upTo(p.instances));
          expect(first, p.id).toContain(says.billedAlone);
          expect(first, p.id).toContain(says.ownAllowance);
        }
      }
    });

    test(`${locale}: the allowance is the dollar cap per 30 days, never a token count`, () => {
      for (const p of PLANS) {
        const line = w.features(p)[1]!;
        expect(line.startsWith(says.cap(p.aiCapUsd)), `${p.id}: ${line}`).toBe(true);
        expect(line.includes(says.each), p.id).toBe(p.instances > 1);
      }
      // A token count is the cap at the price of one model; it is true for that model only.
      for (const s of [w.lead, w.note, ...PLANS.flatMap((p) => w.features(p))])
        expect(s, s).not.toMatch(/\d[\d.,]*\s*(?:\p{L}+\s+){0,2}(?:token|jeton)/iu);
      expect(w.note).toContain(says.depends);
    });

    test(`${locale}: nothing on a card says the instances are included in the price`, () => {
      for (const s of [...Object.values(w.blurb), ...PLANS.flatMap((p) => w.features(p))])
        expect(s, s).not.toMatch(
          /room for|included|inklusive|enthalten|inclus|w cenie|zawart|sisälty|ingår|incluid/i,
        );
    });
  }
});
