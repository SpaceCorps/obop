/**
 * The planned hosted plans with AI (D110, `docs/spec/hosted-ai.md` section 1). One table, kept
 * equal to `crates/kernel/obop-platform/src/plans.rs` (`scripts/lib/plans.test.ts` compares the
 * two). Euro, excluding VAT, per month. The AI allowance is a USD cap per 30 days on the
 * instance's key; "about N tokens" is that cap at the blended price of the default model.
 * Nothing is offered or charged yet: the pricing page says so next to these numbers.
 */
export interface HostedPlan {
  id: "solo" | "team" | "business";
  name: string;
  eur: number;
  instances: number;
  /** The AI cap in USD per 30 days. */
  aiCapUsd: number;
  /** The cap in millions of tokens at the blended price of the default model. */
  approxTokensM: number;
  models: string[];
  rpm: number;
}

export const PLANS: HostedPlan[] = [
  {
    id: "solo",
    name: "Solo",
    eur: 19,
    instances: 1,
    aiCapUsd: 4,
    approxTokensM: 20,
    models: ["Haiku"],
    rpm: 30,
  },
  {
    id: "team",
    name: "Team",
    eur: 49,
    instances: 1,
    aiCapUsd: 12,
    approxTokensM: 65,
    models: ["Haiku", "Sonnet"],
    rpm: 60,
  },
  {
    id: "business",
    name: "Business",
    eur: 129,
    instances: 3,
    aiCapUsd: 35,
    approxTokensM: 190,
    models: ["Haiku", "Sonnet", "Opus"],
    rpm: 120,
  },
];

/** The rule of the table: prices end in 9 (OR-22), and a bigger plan never has less of anything. */
for (const [i, p] of PLANS.entries()) {
  if (p.eur % 10 !== 9) throw new Error(`plan ${p.id}: the price must end in 9`);
  const prev = PLANS[i - 1];
  if (
    prev &&
    (p.eur <= prev.eur || p.aiCapUsd < prev.aiCapUsd || p.models.length < prev.models.length)
  ) {
    throw new Error(`plan ${p.id} is not above ${prev.id}`);
  }
}
