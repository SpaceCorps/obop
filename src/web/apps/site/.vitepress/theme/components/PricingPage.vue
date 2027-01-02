<script setup lang="ts">
import { computed } from "vue";
import { useSite } from "../composables.ts";
import { servers, additions, rates, example } from "../../../data/pricing.ts";
import PageHeader from "./PageHeader.vue";

const { m, href } = useSite();
const contact = computed(
  () => m.value.footer.groups.flatMap((g) => g.links).find((l) => l.href === "/contact/")!.label,
);
const p = computed(() => m.value.pricing);
const choices = computed(() => servers(m.value));
const selected = computed(() => choices.value.find((s) => s.team === example.team)!);
</script>

<template>
  <div class="wrap page pricing">
    <PageHeader />
    <section class="own" aria-labelledby="own-title">
      <div>
        <h2 id="own-title">{{ p.selfHostTitle }} · {{ p.plans[0]!.price }}</h2>
        <p>{{ p.selfHostBody }}</p>
        <p>
          <a :href="href('/apps/crm/#lead-to-invoice')">{{ m.discovery.question }}</a>
        </p>
        <p v-if="m.htmlLang === 'en'">
          <a href="/blog/self-hosting-obop-docker-postgresql/"
            >Try the CRM with Docker Compose and PostgreSQL</a
          >
        </p>
        <a class="btn primary large" :href="href('/docs/getting-started/')">{{ p.cta }}</a>
      </div>
      <div>
        <h3>{{ p.ownAI }}</h3>
        <p>{{ p.ownBody }}</p>
        <a :href="href('/docs/assistant/')">{{ p.ownGuide }} →</a>
      </div>
    </section>
    <div class="hosted">
      <h2>
        {{ p.hosted }} <span class="pricing-status pill warn">{{ p.plannedBadge }}</span>
      </h2>
      <p>{{ p.vmGuide }} {{ p.guidance }}</p>
    </div>

    <div class="calculator">
      <div class="builder">
        <div class="options">
          <section aria-labelledby="server-title">
            <div class="compare">
              <h3 id="server-title">{{ p.serverTitle }}</h3>
              <label
                >{{ p.pace }}
                <select disabled name="pace">
                  <option
                    v-for="(rate, key) in rates"
                    :key="key"
                    :value="rate"
                    :selected="key === 'regular'"
                  >
                    {{ p[key] }}
                  </option>
                </select>
              </label>
            </div>
            <div class="servers">
              <table aria-labelledby="server-title">
                <thead>
                  <tr>
                    <th scope="col">{{ p.team }}</th>
                    <th scope="col">{{ p.traffic }}</th>
                    <th scope="col">{{ p.tokens }}</th>
                    <th scope="col">{{ p.coverage }}</th>
                    <th scope="col">{{ p.privateVm }}</th>
                    <th scope="col">{{ p.dedicatedVm }}</th>
                  </tr>
                </thead>
                <tbody>
                  <tr
                    v-for="s in choices"
                    :key="s.team"
                    :class="{ selected: s === selected }"
                    :data-name="s.name"
                    :data-team="s.team"
                    :data-visitors="s.traffic"
                    :data-tokens="s.credits"
                  >
                    <th scope="row">
                      <strong>{{ s.name }}</strong> · <small>{{ p.team }}</small
                      >{{ s.team }}
                    </th>
                    <td>
                      <small>{{ p.traffic }}</small
                      >≈ {{ s.traffic }}
                    </td>
                    <td>
                      <small>{{ p.tokens }}</small
                      ><strong>{{ s.credits }}</strong>
                    </td>
                    <td>
                      <small>{{ p.coverage }}</small
                      >≈
                      <span class="included-users">{{
                        Math.floor(s.credits / rates.regular)
                      }}</span>
                    </td>
                    <td v-for="offer in s.offers" :key="offer.kind">
                      <label class="server-choice">
                        <small>{{ offer.label }}</small>
                        <span>
                          <input
                            type="radio"
                            name="server"
                            :value="offer.kind + '-' + s.team"
                            :checked="s === selected && offer.kind === 'private'"
                            disabled
                            :data-price="offer.price"
                            :data-vm="offer.label"
                            :data-average="offer.perPerson"
                            :aria-label="
                              [
                                s.name,
                                offer.label,
                                p.monthly,
                                offer.price,
                                offer.vcpu,
                                'vCPU',
                                offer.ram,
                                'RAM',
                                p.team,
                                s.team,
                              ].join(' ')
                            "
                          />
                          <strong>{{ offer.price }}</strong>
                        </span>
                        <small class="spec">{{ offer.vcpu }} vCPU · {{ offer.ram }} RAM</small>
                      </label>
                    </td>
                  </tr>
                </tbody>
              </table>
            </div>
            <p class="fine">{{ p.basis }}</p>
            <p class="fine">{{ p.note }}</p>
          </section>
          <section class="on-prem" aria-labelledby="on-prem-title">
            <div>
              <h3 id="on-prem-title">{{ p.onPrem }}</h3>
              <p>{{ p.onPremBody }}</p>
            </div>
            <a class="btn" :href="href('/contact/#on-premises')">{{ p.onPremCta }} →</a>
          </section>
          <section class="addons" aria-labelledby="tokens-title">
            <h3 id="tokens-title">{{ p.aiTitle }}</h3>
            <p>{{ p.aiLead }}</p>
            <div class="packs" role="group" aria-labelledby="tokens-title">
              <label class="pack" v-for="a in additions" :key="a.usd">
                <span class="pack-top"
                  ><strong>{{ a.credits }} {{ p.tokens }}</strong>
                  <input type="checkbox" disabled :data-usd="a.usd" :data-tokens="a.credits"
                /></span>
                <span class="pack-coverage"
                  >≈ <span>{{ Math.floor(a.credits / rates.regular) }}</span> {{ p.more }}</span
                >
                <b
                  >+${{ a.usd }}
                  <span v-if="a.discount" class="discount">−{{ a.discount }}%</span></b
                >
              </label>
            </div>
            <p class="fine">{{ p.usage }}</p>
          </section>
        </div>
        <aside>
          <div aria-live="polite" aria-atomic="true">
            <div class="estimate">
              <h3>{{ p.estimate }}</h3>
              <p class="amount">{{ selected.offers[0].price }}</p>
              <strong class="vm-type">{{ p.privateVm }}</strong>
              <p class="line pack-price" hidden>
                <span>{{ p.oneTime }}</span
                ><strong></strong>
              </p>
              <p class="reason">
                <strong class="plan-name">{{ selected.name }}</strong> · {{ p.team }}
                <strong class="team-size">{{ selected.team }}</strong> · {{ p.traffic }}
                <strong class="traffic">{{ selected.traffic }}</strong>
              </p>
              <div class="line">
                <span>{{ p.perPerson }}</span
                ><strong class="average">{{ selected.offers[0].perPerson }}</strong>
              </div>
              <div class="line">
                <span>{{ p.includedTokens }}</span
                ><strong class="base-tokens">{{ selected.credits }}</strong>
              </div>
              <div class="line addon-cost" hidden>
                <span>{{ p.extra }}</span
                ><strong>0</strong>
              </div>
              <div class="line total">
                <span>{{ p.covered }}</span
                ><strong>≈ {{ Math.floor(selected.credits / rates.regular) }}</strong>
              </div>
              <p class="fine balance" :data-enough="p.enough" :data-short="p.shortfall">
                {{
                  selected.team <= Math.floor(selected.credits / rates.regular)
                    ? p.enough
                    : p.shortfall +
                      " · " +
                      (selected.team - Math.floor(selected.credits / rates.regular))
                }}
              </p>
            </div>
            <div class="custom">
              <h3>{{ p.enterprise }}</h3>
              <p>{{ p.custom }}</p>
              <a :href="href('/contact/')">{{ contact }} →</a>
            </div>
          </div>
        </aside>
      </div>
    </div>
    <section class="questions">
      <h2>{{ p.faqTitle }}</h2>
      <div class="faq">
        <details v-for="f in p.faq" :key="f.q">
          <summary>{{ f.q }}</summary>
          <p>{{ f.a }}</p>
        </details>
      </div>
    </section>
  </div>
</template>
<style scoped>
.pricing {
  max-inline-size: 78rem;
}
.hosted h2 {
  flex-wrap: wrap;
  letter-spacing: var(--tracking-snug);
}
.hosted p {
  margin-block: 0.5rem 1.65rem;
  color: var(--text-muted);
}

.calculator [hidden] {
  display: none;
}
.builder {
  display: grid;
  margin-block-end: 1.6rem;
  grid-template-columns: minmax(0, 1fr) minmax(18rem, 28%);
  gap: clamp(1.25rem, 3vw, 3rem);
  align-items: start;
}
h2,
h3 {
  margin: 0;
  line-height: 1.25;
  letter-spacing: var(--tracking-snug);
}
h2,
.compare,
.compare label,
.line,
.pack-top {
  display: flex;
  align-items: center;
  gap: 0.65rem;
  flex-wrap: wrap;
}
h2 {
  font-size: var(--text-2xl);
}
h3 {
  font-size: var(--text-lg);
}
.compare,
.line,
.pack-top {
  justify-content: space-between;
}
.compare {
  margin-block-end: 0.8rem;
}
label {
  font-weight: 550;
  font-size: var(--text-sm);
}
input,
select {
  font: inherit;
  font-size: var(--text-md);
  color: var(--text);
  background: var(--surface);
  border: 1px solid var(--border-strong);
  border-radius: var(--radius-md);
  max-inline-size: 100%;
  padding: 0.55rem 0.7rem;
  min-block-size: 2.75rem;
}
.compare label {
  min-inline-size: 0;
  max-inline-size: 100%;
}
select {
  appearance: auto;
  min-inline-size: 0;
  font-size: var(--text-sm);
  inline-size: auto;
  cursor: pointer;
}
input:focus-visible,
select:focus-visible,
summary:focus-visible {
  outline: 2px solid var(--focus);
  outline-offset: 3px;
}
input[type="radio"],
input[type="checkbox"] {
  accent-color: var(--accent-fill);
  min-block-size: 0;
  inline-size: 1.1rem;
  block-size: 1.1rem;
  padding: 0;
  margin: 0;
  cursor: pointer;
}
small,
.fine,
.pack b span {
  font-size: var(--text-sm);
  color: var(--text-muted);
  font-weight: 400;
}
.fine,
.reason,
.addons p,
.custom p,
.own p,
.on-prem p {
  margin: 0.65rem 0 0;
  color: var(--text-muted);
  line-height: 1.5;
}
.servers,
.estimate,
.on-prem,
.own {
  border: 1px solid var(--border);
  border-radius: var(--radius-xl);
  background: var(--surface);
}
.servers {
  overflow: clip;
}
table {
  inline-size: 100%;
  border-collapse: collapse;
  font-variant-numeric: tabular-nums;
}
th,
td {
  padding: 0.78rem 0.75rem;
  text-align: end;
  vertical-align: middle;
}
thead th {
  background: var(--surface-2);
  color: var(--text-muted);
  font-weight: 550;
  font-size: var(--text-sm);
}
tbody :is(th, td) {
  border-block-start: 1px solid var(--border);
}
th:first-child {
  text-align: start;
}
table small {
  display: none;
}
.selected {
  color: var(--accent-ink);
  background: var(--accent-soft);
  box-shadow: inset 0.2rem 0 var(--accent-fill);
}
.server-choice {
  display: flex;
  flex-direction: column;
  justify-content: center;
  align-items: flex-end;
  min-block-size: 2.75rem;
  padding-inline: 0.5rem;
  border-radius: var(--radius-md);
  font: inherit;
}
.server-choice span {
  display: flex;
  align-items: center;
  gap: 0.45rem;
}
.server-choice:has(:enabled) {
  cursor: pointer;
}
.server-choice:has(:enabled):hover {
  background: var(--surface-2);
}
.server-choice:has(:checked) {
  background: var(--surface);
  box-shadow: inset 0 0 0 2px var(--accent-fill);
}
.server-choice:has(:disabled) {
  cursor: not-allowed;
}
@media (min-width: 48.01rem) {
  td:has(.server-choice) {
    padding: 0.4rem;
  }
  .server-choice {
    padding-block: 0.4rem;
  }
}
.server-choice .spec {
  display: block;
  font-size: var(--text-xs);
  margin-block-start: 0.15rem;
}
.on-prem {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 1rem;
  margin-block-start: 1.4rem;
  padding: 1.15rem;
}
.on-prem div {
  flex: 1 1 20rem;
}
.on-prem p {
  margin-block-start: 0.35rem;
}
.on-prem a {
  white-space: normal;
  max-inline-size: 100%;
}
.addons {
  margin-block-start: 1.4rem;
}
.packs {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: 0.6rem;
  margin-block-start: 0.9rem;
}
.pack {
  display: flex;
  flex-direction: column;
  gap: 0.2rem;
  background: var(--surface);
  border: 1px solid var(--border-strong);
  border-radius: var(--radius-lg);
  padding: 0.85rem;
  cursor: pointer;
  font-weight: 400;
}
.pack-top {
  font-size: var(--text-lg);
}
.pack b {
  font-size: var(--text-md);
  margin-block-start: auto;
  padding-block-start: 0.45rem;
}
.pack b .discount {
  color: var(--accent-ink);
  background: var(--accent-soft);
  border-radius: var(--radius-md);
  padding: 0.1rem 0.35rem;
  font-weight: 600;
}
.pack:has(:checked) {
  background: var(--accent-soft);
  color: var(--accent-ink);
  border-color: var(--accent-fill);
}
.pack:has(:enabled):hover {
  border-color: var(--accent-fill);
}
.pack:has(:disabled),
input:disabled,
select:disabled {
  cursor: not-allowed;
}
.estimate {
  padding: 1.4rem;
  box-shadow: var(--shadow-2);
  background: linear-gradient(155deg, var(--accent-soft), var(--surface) 46%);
}
.amount {
  font-size: var(--text-4xl);
  font-weight: 650;
  letter-spacing: -0.04em;
  margin: 0.45rem 0 0;
}
.line {
  margin-block-start: 1rem;
}
.total {
  border-block-start: 1px solid var(--border);
  padding-block-start: 1rem;
  color: var(--accent-ink);
  font-weight: 600;
}
.total strong {
  font-size: var(--text-xl);
}
.custom a {
  display: inline-block;
  margin-block-start: 0.65rem;
  color: var(--accent-ink);
  font-weight: 550;
}
.pricing {
  overflow-wrap: anywhere;
}
.pricing .pill {
  white-space: normal;
}
.custom {
  margin: 1.65rem 0.5rem 0;
}
.custom p,
.own p {
  margin-block-end: 0;
}
.own {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 2rem;
  margin-block: 0 2.4rem;
  padding: 1.55rem 1.7rem;
  background: linear-gradient(115deg, var(--surface), var(--accent-soft));
}
.own p {
  margin-block: 0.55rem 0.95rem;
  line-height: 1.5;
}
.own h3 {
  font-size: var(--text-xl);
}
.own div + div {
  border-inline-start: 1px solid var(--border-strong);
  padding-inline-start: 2rem;
}
.own a:not(.btn) {
  color: var(--accent-ink);
  font-weight: 550;
}
@media (max-width: 48rem) {
  .own {
    grid-template-columns: minmax(0, 1fr);
    gap: 1.2rem;
  }
  .own div + div {
    border-inline-start: 0;
    border-block-start: 1px solid var(--border-strong);
    padding-inline-start: 0;
    padding-block-start: 1.2rem;
  }
}
.own a {
  flex: none;
}
.questions {
  margin-block-start: 2.6rem;
}
.questions h2 {
  margin-block-end: 1.25rem;
}
@media (min-width: 68rem) and (min-height: 44rem) {
  aside {
    position: sticky;
    inset-block-start: var(--nav-offset);
  }
}

@media (max-width: 68rem) {
  .builder {
    grid-template-columns: minmax(0, 1fr);
  }

  .custom {
    margin-block-start: 1rem;
  }
}
@media (max-width: 48rem) {
  .packs {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }
  .own,
  .estimate {
    padding: 1rem;
  }
  .own a {
    flex: auto;
    white-space: normal;
    max-inline-size: 100%;
  }
  h2 {
    font-size: var(--text-xl);
  }
  table,
  tbody {
    display: block;
  }
  thead {
    position: absolute;
    inline-size: 1px;
    block-size: 1px;
    overflow: hidden;
    clip-path: inset(50%);
  }
  tbody tr {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    padding: 0.75rem 1rem;
    gap: 0.55rem;
  }
  tbody tr + tr {
    border-block-start: 1px solid var(--border);
  }
  tbody :is(th, td) {
    padding: 0;
    border: 0;
    text-align: start;
  }
  .server-choice {
    align-items: flex-start;
    padding: 0.5rem;
    border: 1px solid var(--border-strong);
    gap: 0.25rem;
    block-size: 100%;
  }
  tbody td:nth-child(4) {
    grid-column: 1/-1;
  }
  tbody th {
    grid-column: 1/-1;
  }
  table small {
    display: block;
  }
  tbody th small {
    display: inline;
    margin-inline-end: 0.4rem;
  }
}
@media (max-width: 24rem) {
  .packs,
  tbody tr {
    grid-template-columns: minmax(0, 1fr);
  }
  .amount {
    font-size: var(--text-2xl);
  }
  .own,
  .estimate,
  tbody tr {
    padding: 0.75rem;
  }
  .own a {
    padding-inline: 0.4rem;
  }
}
</style>
