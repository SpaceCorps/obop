// Test code only: the plans as `GET /api/platform/plans` sends them, read from the table the control
// plane charges and caps by (`crates/kernel/obop-platform/src/plans.rs`). A test of the cards that held
// numbers, names or a currency of its own would go on passing when the table changed.
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import type { Plan } from "./api.ts";

// A path, not a URL object: the page's own `URL` of the test environment is not Node's.
const here = dirname(fileURLToPath(import.meta.url));

export function plansOfServer(): Plan[] {
  const rust = readFileSync(
    resolve(here, "../../../../crates/kernel/obop-platform/src/plans.rs"),
    "utf8",
  );
  const table = rust.slice(rust.indexOf("pub const PLANS"), rust.indexOf("pub fn plan("));
  const currency = /"currency": "(\w+)"/.exec(rust)![1]!;
  return [...table.matchAll(/Plan \{([^}]*)\}/g)].map(([, body = ""]) => {
    const text = (field: string) => new RegExp(`\\b${field}: "([^"]*)"`).exec(body)![1]!;
    const number = (field: string) => Number(new RegExp(`\\b${field}: (\\d+)`).exec(body)![1]);
    const list = /models: &\[([^\]]*)\]/.exec(body)![1]!;
    return {
      id: text("id") as Plan["id"],
      name: text("name"),
      price_eur: number("price_eur"),
      currency,
      instances: number("instances"),
      ai_cap_usd: number("ai_cap_usd"),
      approx_tokens: number("approx_tokens_m") * 1_000_000,
      models: [...list.matchAll(/"([^"]+)"/g)].map((m) => m[1]!),
      rpm: number("rpm"),
    };
  });
}
