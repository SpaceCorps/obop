import { HOSTING } from "./hosting.ts";
import type { Messages } from "../i18n/types.ts";

// Provisional monthly obop usage units for the public estimate. No checkout or provider budgets.
// Planning examples for steady traffic, not account limits or measured throughput.
const sizes = [
  { team: 5, visitors: 5000, tokens: 5 },
  { team: 15, visitors: 20000, tokens: 10 },
  { team: 25, visitors: 50000, tokens: 20 },
  { team: 50, visitors: 100000, tokens: 30 },
  { team: 100, visitors: 250000, tokens: 60 },
  { team: 300, visitors: 500000, tokens: 150 },
];
export const example = { team: 10, visitors: 12000 };
export const rates = { occasional: 1, regular: 2, daily: 5 };
export const additions = [
  { usd: 20, tokens: 20 },
  { usd: 50, tokens: 50 },
  { usd: 200, tokens: 200 },
  { usd: 500, tokens: 500 },
];

export function servers({ pricing: p, htmlLang }: Messages) {
  const money = new Intl.NumberFormat(htmlLang, { style: "currency", currency: "EUR" });
  return HOSTING.servers.map(({ vcpu, ramGb, storageGb, eur }, i) => ({
    ...sizes[i]!,
    perPerson: money.format(eur / sizes[i]!.team),
    traffic: sizes[i]!.visitors.toLocaleString(htmlLang),
    vcpu,
    ram: ramGb + " " + p.unit,
    storage: storageGb + " " + p.unit,
    price: p.plans[i + 1]!.price,
  }));
}
