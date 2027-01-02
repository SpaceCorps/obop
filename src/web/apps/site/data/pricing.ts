import { HOSTING } from "./hosting.ts";
import type { Messages } from "../i18n/types.ts";

// Illustrative usage, not limits on the number of users or measured throughput.
export const example = HOSTING.servers[1]!;
export const rates = { occasional: 1, regular: 2, daily: 5 };
// One-time purchases, priced against the standard $1 per credit.
export const additions = [
  { credits: 10, usd: 10 },
  { credits: 25, usd: 24 },
  { credits: 50, usd: 45 },
  { credits: 100, usd: 85 },
  { credits: 250, usd: 210 },
  { credits: 500, usd: 400 },
].map((pack) => ({ ...pack, discount: Math.round(100 * (1 - pack.usd / pack.credits)) }));

export function servers({ pricing: p, htmlLang }: Messages) {
  const money = new Intl.NumberFormat(htmlLang, { style: "currency", currency: "EUR" });
  return HOSTING.servers.map(
    ({ name, credits, team, visitors, vcpu, ramGb, storageGb, sharedEur, eur }, i) => ({
      name,
      credits,
      team,
      visitors,
      traffic: visitors.toLocaleString(htmlLang),
      vcpu,
      ram: ramGb + " " + p.unit,
      storage: storageGb + " " + p.unit,
      offers: [
        {
          kind: "shared",
          label: p.sharedVm,
          price: p.plans[i + 1]!.sharedPrice!,
          perPerson: money.format(sharedEur / team),
        },
        {
          kind: "dedicated",
          label: p.dedicatedVm,
          price: p.plans[i + 1]!.price,
          perPerson: money.format(eur / team),
        },
      ] as const,
    }),
  );
}
