// Planned Team prices per instance, in euros per month excluding VAT.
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
  /** The provider's list price of this size on 2027-01-02, for the check below. */
  providerEur: number;
  /** Per instance on a shared VM, or for the whole VM. */
  sharedEur: number;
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
      sharedEur: 19,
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
      sharedEur: 49,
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
      sharedEur: 129,
      eur: 199,
    },
    {
      name: "Team XL",
      credits: 180,
      team: 100,
      visitors: 250000,
      vcpu: 8,
      ramGb: 16,
      storageGb: 20,
      providerEur: 88.2,
      sharedEur: 229,
      eur: 349,
    },
    {
      name: "Team XXL",
      credits: 350,
      team: 200,
      visitors: 500000,
      vcpu: 16,
      ramGb: 32,
      storageGb: 20,
      providerEur: 224,
      sharedEur: 449,
      eur: 699,
    },
  ],
  extraStorage: { blockGb: 50, providerEur: 5, eur: 10 },
};

// Only the dedicated price must cover a whole VM at three times the provider rate.
for (const s of HOSTING.servers) {
  if (s.sharedEur <= 0 || s.sharedEur >= s.eur)
    throw new Error(`Invalid shared price for ${s.name}`);
  if (s.eur < 3 * s.providerEur)
    throw new Error(`hosting price ${s.eur} must be twice ${s.providerEur}`);
}
if (HOSTING.extraStorage.eur !== 2 * HOSTING.extraStorage.providerEur) {
  throw new Error("extra storage is priced below three times the provider's block price");
}
