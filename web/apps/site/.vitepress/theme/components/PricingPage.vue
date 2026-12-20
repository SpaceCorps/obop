<script setup lang="ts">
import { useSite } from "../composables.ts";
import PageHeader from "./PageHeader.vue";
import { PLANS } from "../../../data/plans.ts";
import { PLAN_WORDS as W } from "../../../i18n/plans-words.ts";

const { m, href } = useSite();
</script>

<template>
  <div class="wrap page">
    <PageHeader>
      <p class="planned-badge">
        <span class="pill warn">{{ m.pricing.plannedBadge }}</span>
      </p>
    </PageHeader>
    <div class="plans">
      <article v-for="p in m.pricing.plans" :key="p.name" :class="{ hl: p.highlight }">
        <h2>{{ p.name }}</h2>
        <p class="price">
          {{ p.price }}<small>{{ p.period }}</small>
        </p>
        <p class="blurb">{{ p.blurb }}</p>
        <ul class="plan-list">
          <li v-for="f in p.features" :key="f">{{ f }}</li>
        </ul>
      </article>
    </div>
    <p class="fine center">{{ m.pricing.note }}</p>
    <!-- The plans of D110 are a proposal the owner has not decided: the heading and the label say
         so in the reader's language, the body is English and marked so (UI guidelines, rule 8).
         Audit SGN6. -->
    <section class="ai-plans" aria-labelledby="ai-plans-title">
      <h2 id="ai-plans-title" class="center">{{ m.pricing.proposedTitle }}</h2>
      <p class="center">
        <span class="pill warn">{{ m.pricing.proposedBadge }}</span>
      </p>
      <div lang="en">
        <p class="blurb center">{{ W.lead }}</p>
        <div class="plans">
          <article v-for="p in PLANS" :key="p.id" :class="{ hl: p.id === 'team' }">
            <h3>{{ p.name }}</h3>
            <p class="price">
              {{ W.eur(p.eur) }}<small>{{ W.period }}</small>
            </p>
            <p class="blurb">{{ W.blurb[p.id] }}</p>
            <ul class="plan-list">
              <li v-for="f in W.features(p)" :key="f">{{ f }}</li>
            </ul>
          </article>
        </div>
        <p class="fine center">{{ W.note }}</p>
      </div>
    </section>
    <div class="narrow-block">
      <h2>{{ m.pricing.selfHostTitle }}</h2>
      <p>{{ m.pricing.selfHostBody }}</p>
      <h2>{{ m.pricing.hostingTitle }}</h2>
      <p>{{ m.pricing.hostingBody }}</p>
      <h2>{{ m.pricing.faqTitle }}</h2>
      <div class="faq">
        <details v-for="f in m.pricing.faq" :key="f.q">
          <summary>{{ f.q }}</summary>
          <p>{{ f.a }}</p>
        </details>
      </div>
      <p>
        <a class="btn primary large" :href="href('/docs/getting-started/')">{{ m.pricing.cta }}</a>
      </p>
    </div>
  </div>
</template>
