<script setup lang="ts">
import { computed } from "vue";
import { useSite } from "../composables.ts";
import { servers, additions, recommended } from "../../../data/pricing.ts";
import PageHeader from "./PageHeader.vue";

const { m, href } = useSite();
const contact = computed(
  () => m.value.footer.groups.flatMap((g) => g.links).find((l) => l.href === "/contact/")!.label,
);
const p = computed(() => m.value.pricing);
const choices = computed(() => servers(p.value));
const selected = computed(() => choices.value[recommended]!);
</script>

<template>
  <div class="wrap page pricing">
    <PageHeader
      ><p class="pricing-status">
        <span class="pill warn">{{ p.plannedBadge }}</span>
      </p></PageHeader
    >
    <div class="builder">
      <div class="options">
        <section aria-labelledby="server-title">
          <h2 id="server-title"><span class="step">1</span>{{ p.serverTitle }}</h2>
          <p>{{ p.guidance }}</p>
          <div class="servers" role="radiogroup" aria-labelledby="server-title">
            <div aria-hidden="true" class="row heading">
              <span>{{ p.server }}</span
              ><span>vCPU</span><span>RAM</span><span>{{ p.tokens }}</span
              ><span>{{ p.monthly }}</span>
            </div>
            <label
              v-for="(s, i) in choices"
              :key="s.name"
              class="row choice"
              :class="{ selected: recommended === i }"
            >
              <span class="name"
                ><input
                  disabled
                  type="radio"
                  name="server"
                  :value="i"
                  :checked="i === recommended"
                  :data-price="s.price"
                  :data-name="s.name"
                  :data-tokens="s.tokens"
                  :data-spec="s.vcpu + ' vCPU · ' + s.ram + ' RAM · ' + s.storage + ' NVMe'"
                /><strong>{{ s.name }}</strong
                ><span v-if="i === recommended" class="rec">{{ p.recommended }}</span></span
              >
              <span>{{ s.vcpu }}<small> vCPU</small></span
              ><span>{{ s.ram }}<small> RAM</small></span>
              <span
                >{{ s.tokens }}<small>&nbsp;{{ p.tokens }}</small></span
              ><strong
                >{{ s.price }}<small>{{ p.plans[1]!.period }}</small></strong
              >
            </label>
          </div>
          <p class="fine">{{ p.note }}</p>
        </section>
        <section class="addons" aria-labelledby="tokens-title">
          <h2 id="tokens-title">
            <span class="step">2</span>{{ p.aiTitle }}
            <span class="optional">{{ p.optional }}</span>
          </h2>
          <p>{{ p.aiLead }}</p>
          <div class="packs" role="radiogroup" aria-labelledby="tokens-title">
            <label
              v-for="(a, i) in additions"
              :key="a.usd"
              class="choice pack"
              :class="{ selected: i === 0 }"
            >
              <input
                disabled
                type="radio"
                name="extra"
                :value="i"
                :checked="i === 0"
                :data-usd="a.usd"
                :data-tokens="a.tokens"
              />
              <strong v-if="a.tokens">+{{ a.tokens }}</strong
              ><span v-else>{{ p.included }}</span>
              <span v-if="a.tokens">{{ p.tokens }}</span>
              <b
                >${{ a.usd }}<span>{{ p.plans[1]!.period }}</span></b
              >
            </label>
          </div>
        </section>
      </div>
      <aside>
        <div class="estimate">
          <h2>{{ p.estimate }}</h2>
          <div aria-live="polite" aria-atomic="true">
            <p class="amount">
              <b class="base-price">{{ selected.price }}</b
              ><span class="boost-price"></span>
            </p>
            <div class="line">
              <strong class="size-name">{{ selected.name }}</strong
              ><strong class="size-price">{{ selected.price }}</strong>
            </div>
            <div class="spec">
              {{ selected.vcpu }} vCPU · {{ selected.ram }} RAM · {{ selected.storage }} NVMe
            </div>
            <div class="line">
              <span>{{ p.tokens }}</span
              ><strong class="base-tokens">{{ selected.tokens }}</strong>
            </div>
            <div class="line">
              <span>{{ p.extra }}<span class="extra-cost"></span></span
              ><strong class="extra-tokens">+0</strong>
            </div>
            <div class="line total">
              <strong>{{ p.total }}</strong
              ><strong>{{ selected.tokens }}</strong>
            </div>
          </div>
          <p class="fine">{{ p.plannedBadge }}</p>
        </div>
        <div class="custom">
          <h3>{{ p.enterprise }}</h3>
          <p>{{ p.custom }}</p>
          <a :href="href('/contact/')">{{ contact }} →</a>
        </div>
      </aside>
    </div>
    <section class="own">
      <div>
        <h2>{{ p.selfHostTitle }} · {{ p.plans[0]!.price }}</h2>
        <p>{{ p.selfHostBody }}</p>
      </div>
      <a class="btn primary large" :href="href('/docs/getting-started/')">{{ p.cta }}</a>
    </section>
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
.pricing-status {
  margin-block: 1rem 0;
}
.builder {
  display: grid;
  grid-template-columns: minmax(0, 1fr) minmax(19rem, 29%);
  gap: clamp(1.5rem, 4vw, 4rem);
  align-items: start;
}
h2,
h3 {
  margin: 0;
  line-height: 1.25;
  letter-spacing: var(--tracking-snug);
}
h2 {
  display: flex;
  align-items: center;
  gap: 0.65rem;
  font-size: var(--text-2xl);
}
.step,
.rec {
  color: var(--accent-ink);
  background: var(--accent-soft);
  border-radius: var(--radius-pill);
  font-weight: 600;
}
.step {
  font-size: var(--text-md);
  display: grid;
  place-items: center;
  inline-size: 1.85rem;
  block-size: 1.85rem;
  flex: none;
}
section > p,
.custom p,
.own p {
  color: var(--text-muted);
  margin: 0.65rem 0 1.2rem;
  line-height: 1.55;
}
.servers,
.estimate,
.own {
  border: 1px solid var(--border);
  border-radius: var(--radius-xl);
  background: var(--surface);
}
.servers {
  overflow: clip;
}
.row {
  display: grid;
  grid-template-columns: minmax(0, 2.4fr) 0.65fr 0.85fr 1fr 1fr;
  align-items: center;
  gap: 0.65rem;
  padding: 0.77rem 1.1rem;
  text-align: end;
  font-variant-numeric: tabular-nums;
}
.heading {
  color: var(--text-muted);
  font-size: var(--text-sm);
  background: var(--surface-2);
  font-weight: 550;
  padding-block: 0.7rem;
}
.row > :first-child {
  text-align: start;
}
.row.choice {
  border-block-start: 1px solid var(--border);
}
.name {
  display: flex;
  align-items: center;
  gap: 0.65rem;
  flex-wrap: wrap;
}
.rec {
  font-size: var(--text-xs);
  padding: 0.12rem 0.5rem;
  background: var(--accent-fill);
  color: var(--on-accent);
}
.choice {
  cursor: pointer;
  position: relative;
}
.choice:has(input:enabled):hover {
  background: var(--surface-2);
}
.choice.selected {
  color: var(--accent-ink);
  background: var(--accent-soft);
}
.row.selected {
  box-shadow: inset 0.22rem 0 var(--accent-fill);
}
input {
  cursor: pointer;
  accent-color: var(--accent-fill);
  margin: 0;
  inline-size: 1.05rem;
  block-size: 1.05rem;
  flex: none;
}
input:focus-visible {
  outline: 2px solid var(--focus);
  outline-offset: 3px;
}
.row small {
  position: absolute;
  inline-size: 1px;
  block-size: 1px;
  overflow: hidden;
  clip-path: inset(50%);
}
.fine {
  font-size: var(--text-sm);
  margin-block-start: 0.8rem;
}
.addons {
  margin-block-start: 2.1rem;
}
.optional,
.spec,
.pack b span {
  color: var(--text-muted);
  font-size: var(--text-sm);
  font-weight: 400;
  letter-spacing: normal;
}
.packs {
  display: grid;
  grid-template-columns: repeat(5, minmax(0, 1fr));
  gap: 0.6rem;
}
.pack {
  border: 1px solid var(--border-strong);
  border-radius: var(--radius-lg);
  padding: 0.95rem 0.8rem;
  display: flex;
  align-items: start;
  flex-direction: column;
  gap: 0.2rem;
  font-size: var(--text-sm);
  overflow-wrap: anywhere;
}
.pack strong {
  font-size: var(--text-xl);
}
.pack b {
  font-size: var(--text-md);
  margin-block-start: auto;
  padding-block-start: 0.45rem;
}
.pack input {
  margin-block-end: 0.4rem;
}
.pack.selected {
  border-color: var(--accent-fill);
  box-shadow: 0 0 0 1px var(--accent-fill);
}
.estimate {
  padding: 1.5rem;
  box-shadow: var(--shadow-2);
  background: linear-gradient(155deg, var(--accent-soft), var(--surface) 46%);
}
.estimate h2,
h3 {
  font-size: var(--text-lg);
}
.amount {
  font-size: var(--text-4xl);
  font-weight: 650;
  letter-spacing: -0.04em;
  margin: 0.45rem 0 0;
  padding-block-end: 1rem;
  border-block-end: 1px solid var(--border);
}
.amount .boost-price,
.total {
  color: var(--accent-ink);
}
.line,
.own {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 1rem;
}
.line {
  margin-block-start: 1rem;
}
.spec {
  margin-block-start: 0.25rem;
}
.total {
  border-block-start: 1px solid var(--border);
  padding-block-start: 1rem;
}
.total strong:last-child {
  font-size: var(--text-2xl);
}
.estimate .fine {
  margin: 1rem 0 0;
  color: var(--text-muted);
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
.choice.selected:hover {
  background: var(--accent-soft);
}

.custom {
  margin: 1.65rem 0.5rem 0;
}
.custom p,
.own p {
  margin-block-end: 0;
}
.own {
  margin-block: 2.6rem;
  padding: 1.6rem;
  background: var(--surface-2);
}
.own p {
  max-inline-size: 47rem;
}
.own a {
  flex: none;
}
.questions h2 {
  margin-block-end: 1.25rem;
}
@media (min-width: 68rem) and (min-height: 44rem) {
  aside {
    position: sticky;
    inset-block-start: 6rem;
  }
}
@media (max-width: 68rem) {
  .builder {
    grid-template-columns: minmax(0, 1fr);
  }
  .estimate {
    max-inline-size: none;
  }
  .own {
    flex-wrap: wrap;
  }
}
@media (max-width: 48rem) {
  .row {
    grid-template-columns: auto auto 1fr;
    gap: 0.35rem 0.7rem;
    text-align: start;
    padding: 0.85rem;
  }
  .row small {
    position: static;
    overflow: visible;
    clip-path: none;
    font-size: inherit;
  }
  .heading {
    display: none;
  }
  .row.choice:nth-child(2) {
    border: 0;
  }
  .name {
    grid-column: span 2;
  }
  .row > strong {
    grid-row: 1;
    grid-column: 3;
    text-align: end;
  }
  .row > span:not(.name) {
    font-size: var(--text-sm);
  }
  .packs {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }
  .pack:first-child {
    grid-column: 1/-1;
    flex-direction: row;
    align-items: center;
  }
  .pack:first-child input {
    margin: 0 0.45rem 0 0;
  }
  .pack:first-child b {
    margin: 0 0 0 auto;
    padding: 0;
  }
  h2 {
    flex-wrap: wrap;
    font-size: var(--text-xl);
  }
  .own,
  .estimate {
    padding: 1.1rem;
  }
  .own a {
    flex: auto;
    white-space: normal;
  }
}
@media (max-width: 26rem) {
  .row {
    grid-template-columns: 1fr 1fr;
  }
  .name {
    grid-column: 1/-1;
  }
  .row > strong {
    grid-column: 2;
    grid-row: 3;
  }
  .row > span:nth-child(3) {
    text-align: end;
  }
  .pack b span {
    display: block;
  }
}
@media (max-width: 19rem) {
  .row,
  .packs {
    grid-template-columns: minmax(0, 1fr);
  }
  .row > strong,
  .name {
    grid-column: 1;
    grid-row: auto;
  }
  .row > strong,
  .row > span:nth-child(3) {
    text-align: start;
  }
  .pack:first-child,
  .line {
    flex-wrap: wrap;
  }
  .estimate,
  .own,
  .row {
    padding: 0.65rem;
  }
  .own a {
    max-inline-size: 100%;
    padding-inline: 0.4rem;
  }
  .amount {
    font-size: var(--text-2xl);
  }
}
</style>
