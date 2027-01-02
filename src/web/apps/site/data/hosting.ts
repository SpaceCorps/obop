// Planned Team prices per instance, in euros per month excluding VAT.
// These public estimates do not enable paid plans on the control plane.
export interface Machine {
  vcpu: number;
  ramGb: number;
  /** Monthly App Runtime price in Finland and Germany, checked 2027-01-02. */
  providerEur: number;
  eur: number;
}

export interface HostedServer {
  name: string;
  credits: number;
  team: number;
  visitors: number;
  storageGb: number;
  /** One VM per customer in both cases. Only the CPU allocation differs in kind. */
  privateVm: Machine;
  dedicatedVm: Machine;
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
      storageGb: 20,
      privateVm: { vcpu: 1, ramGb: 1, providerEur: 9, eur: 29 },
      dedicatedVm: { vcpu: 2, ramGb: 8, providerEur: 54, eur: 169 },
    },
    {
      name: "Team M",
      credits: 30,
      team: 15,
      visitors: 20000,
      storageGb: 20,
      privateVm: { vcpu: 2, ramGb: 2, providerEur: 17.8, eur: 79 },
      dedicatedVm: { vcpu: 4, ramGb: 16, providerEur: 100.7, eur: 309 },
    },
    {
      name: "Team L",
      credits: 90,
      team: 50,
      visitors: 100000,
      storageGb: 20,
      privateVm: { vcpu: 4, ramGb: 8, providerEur: 45, eur: 199 },
      dedicatedVm: { vcpu: 8, ramGb: 32, providerEur: 199.5, eur: 599 },
    },
    {
      name: "Team XL",
      credits: 180,
      team: 100,
      visitors: 250000,
      storageGb: 20,
      privateVm: { vcpu: 8, ramGb: 16, providerEur: 88.2, eur: 349 },
      dedicatedVm: { vcpu: 16, ramGb: 64, providerEur: 397.1, eur: 1199 },
    },
    {
      name: "Team XXL",
      credits: 350,
      team: 200,
      visitors: 500000,
      storageGb: 20,
      privateVm: { vcpu: 16, ramGb: 32, providerEur: 224, eur: 699 },
      dedicatedVm: { vcpu: 32, ramGb: 128, providerEur: 792.3, eur: 2399 },
    },
  ],
  extraStorage: { blockGb: 50, providerEur: 5, eur: 10 },
};

// Each offer must cover a full VM of the right CPU type at 3× its monthly rate.
for (const s of HOSTING.servers) {
  if (s.privateVm.eur >= s.dedicatedVm.eur) throw new Error(`Invalid VM price order for ${s.name}`);
  for (const vm of [s.privateVm, s.dedicatedVm]) {
    if (vm.eur < 3 * vm.providerEur)
      throw new Error(`${s.name} price ${vm.eur} is below three times ${vm.providerEur}`);
  }
}
if (HOSTING.extraStorage.eur !== 2 * HOSTING.extraStorage.providerEur) {
  throw new Error("Extra storage must cost twice the provider's block price");
}
