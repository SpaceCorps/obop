import { readFileSync } from "node:fs";
import { describe, expect, test } from "vite-plus/test";
import { PLANS } from "../../data/plans.ts";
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
      name: /name: "([^"]+)"/.exec(body)![1],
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
    expect(PLANS).toEqual(want);
  });

  // The page writes its prices with a euro sign and says "in euro"; the control plane sends the
  // currency with each plan, and Stripe takes the payment in it (audit SGN11).
  test("are priced in the currency of the control plane", () => {
    const currency = /"currency": "(\w+)"/.exec(rust)![1]!;
    expect(currency).toBe("EUR");
    const said = new Intl.NumberFormat("en", {
      style: "currency",
      currency,
      maximumFractionDigits: 0,
    });
    for (const p of PLANS) expect(PLAN_WORDS.eur(p.eur), p.id).toBe(said.format(p.eur));
    expect(PLAN_WORDS.note).toContain("in euro per month");
  });
});

// The control plane makes one subscription per instance, at the price of the plan that instance is
// on, with its own AI allowance; a plan's count is the most an account may hold (docs/DEPLOY.md,
// "Hosted plans, Stripe and the llmproxy"). A card must not read as three instances for the price
// (D110, audit SGN3, DOC6).
describe("what the cards say about instances", () => {
  test("a plan that holds more than one says each is billed on its own", () => {
    for (const p of PLANS) {
      const first = PLAN_WORDS.features(p)[0]!;
      if (p.instances === 1) expect(first, p.id).toBe("1 instance");
      else {
        expect(first, p.id).toContain(`Up to ${p.instances} instances`);
        expect(first, p.id).toContain("billed on its own");
        expect(first, p.id).toContain("its own AI allowance");
      }
    }
  });

  test("the allowance is the dollar cap a month, never a token count", () => {
    for (const p of PLANS) {
      const line = PLAN_WORDS.features(p).find((f) => f.startsWith("AI allowance"))!;
      expect(line, p.id).toContain(`US$${p.aiCapUsd} a month`);
      if (p.instances > 1) expect(line, p.id).toContain("for each instance");
    }
    // A token count is the cap at the price of one model; it is true for that model only.
    const words = [
      PLAN_WORDS.lead,
      PLAN_WORDS.note,
      ...PLANS.flatMap((p) => PLAN_WORDS.features(p)),
    ];
    for (const w of words) expect(w, w).not.toMatch(/million tokens|about [\d.]+ ?(?:million|M)/i);
    expect(PLAN_WORDS.note).toContain("depends on the model");
    expect(PLAN_WORDS.note).toContain("starts again on the first of each month");
  });

  test("nothing on a card says the instances are included in the price", () => {
    const words = [
      ...Object.values(PLAN_WORDS.blurb),
      ...PLANS.flatMap((p) => PLAN_WORDS.features(p)),
    ];
    for (const w of words)
      expect(w, w).not.toMatch(/room for|instances? included|included instances?/i);
  });
});
