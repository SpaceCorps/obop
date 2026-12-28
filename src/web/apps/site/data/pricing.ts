import { HOSTING } from "./hosting.ts";
import type { Messages } from "../i18n/types.ts";

// Provisional monthly obop usage units for the public estimate. No checkout or provider budgets.
const sizes = [
  { name: "Starter", tokens: 5 },
  { name: "Team", tokens: 10 },
  { name: "Plus", tokens: 20 },
  { name: "Pro", tokens: 30 },
  { name: "Scale", tokens: 60 },
  { name: "Max", tokens: 150 },
];
export const recommended = 1;
export const additions = [
  { usd: 0, tokens: 0 },
  { usd: 20, tokens: 20 },
  { usd: 50, tokens: 50 },
  { usd: 200, tokens: 200 },
  { usd: 500, tokens: 500 },
];

export function servers(p: Messages["pricing"]) {
  return HOSTING.servers.map(({ vcpu, ramGb, storageGb }, i) => ({
    ...sizes[i]!,
    vcpu,
    ram: ramGb + " " + p.unit,
    storage: storageGb + " " + p.unit,
    price: p.plans[i + 1]!.price,
  }));
}
