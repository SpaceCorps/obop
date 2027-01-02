// Planned Team prices per dedicated server, in euros per month excluding VAT.
// These public estimates do not enable paid plans on the control plane.
export interface HostedServer {
  name: string;
  credits: number;
  team: number;
  visitors: number;
  vcpu: number;
  ramGb: number;
  /** NVMe storage included. */
  storageGb: number;
  /** The provider's list price of this size on 2026-10-27, for the check below. */
  providerEur: number;
  /** What we plan to charge. */
  eur: number;
}

export const HOSTING: {
  servers: HostedServer[];
  extraStorage: { blockGb: number; providerEur: number; eur: number };
} = {
  servers: [
    {
      name: "Team S",
      credits: 10,
      team: 5,
      visitors: 5000,
      vcpu: 1,
      ramGb: 1,
      storageGb: 20,
      providerEur: 9,
      eur: 29,
    },
    {
      name: "Team M",
      credits: 30,
      team: 15,
      visitors: 20000,
      vcpu: 2,
      ramGb: 2,
      storageGb: 20,
      providerEur: 17.8,
      eur: 79,
    },
    {
      name: "Team L",
      credits: 90,
      team: 50,
      visitors: 100000,
      vcpu: 4,
      ramGb: 8,
      storageGb: 20,
      providerEur: 45,
      eur: 199,
    },
  ],
  extraStorage: { blockGb: 50, providerEur: 5, eur: 15 },
};

/** The rule of the ruling, checked whenever the site is built: never below three times the provider. */
for (const s of HOSTING.servers) {
  if (s.eur < 3 * s.providerEur)
    throw new Error(`hosting price ${s.eur} is below three times ${s.providerEur}`);
}
if (HOSTING.extraStorage.eur < 3 * HOSTING.extraStorage.providerEur) {
  throw new Error("extra storage is priced below three times the provider's block price");
}
