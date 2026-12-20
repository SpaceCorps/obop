import { PLANS } from "../data/plans.ts";

/**
 * The words of the planned hosted plans with AI (D110). English only so far: the pricing page
 * marks the section `lang="en"` in the other languages instead of passing the English off as
 * theirs (UI guidelines, rule 8). Numbers come from `data/plans.ts`.
 */
export const PLAN_WORDS = {
  title: "Hosted obop with an AI agent (planned)",
  lead: "One click: sign up, pick a plan, pay and get your own instance with every module and an agent that works through the same commands as you do. You choose how much it does on its own, from read only to full, and every change it proposes waits in your approvals inbox unless you say otherwise.",
  note: "Planned prices in euro per month, excluding VAT. The AI allowance is a monthly cap on your instance's key at SpaceCorps' model proxy; about N tokens is that cap at the price of the default model, and a stronger model uses it faster. Every plan has every module. Planned, not yet offered or charged: nothing is charged today. Self-hosters can use their own AI key with no plan at all.",
  period: "/month",
  eur: (n: number) => `€${n}`,
  blurb: {
    solo: "For one small business and its first agent.",
    team: "More AI, and a stronger model for harder work.",
    business: "The biggest allowance and all three models.",
  } as Record<string, string>,
  features: (p: (typeof PLANS)[number]) => [
    // The count is the most an account may hold, not what the price includes: every instance is
    // its own subscription, billed at the plan it is on, with its own allowance (audit SGN3, DOC6).
    p.instances === 1
      ? "1 instance"
      : `Up to ${p.instances} instances. Each one is billed on its own and has its own AI allowance.`,
    `AI allowance: about ${p.approxTokensM} million tokens a month`,
    `Models: ${p.models.join(", ")}`,
    `Up to ${p.rpm} AI requests a minute`,
    "Every module, no held-back feature",
  ],
};
