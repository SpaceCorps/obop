import { readFileSync } from "node:fs";
import { describe, expect, test } from "vite-plus/test";
import { PLANS } from "../../data/plans.ts";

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
