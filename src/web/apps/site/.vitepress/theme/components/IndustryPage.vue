<script setup lang="ts">
import { computed } from "vue";
import catalog from "../../../.generated/industries.json";
import { useSite } from "../composables.ts";
import Tile from "./Tile.vue";
const { fm, signUp } = useSite();
const item = computed(() => catalog.find((i) => i.slug === fm.value["industry"]));
const groups = [...new Set(catalog.map((i) => i.group))].map((group) => ({
  group,
  items: catalog
    .filter((i) => i.group === group)
    .sort((a, b) => a.name.localeCompare(b.name, "en")),
}));
</script>

<template>
  <article v-if="item" class="industry-story">
    <header class="industry-heading">
      <a href="/industries/">All industries</a> <span aria-hidden="true"> / </span> {{ item.group }}
      <h1>
        <em>{{ item.name }}</em> with obop
      </h1>
      <p>{{ item.title }}</p>
      <div class="industry-actions">
        <a
          v-if="signUp"
          class="btn primary large"
          target="_self"
          :href="'/app/?industry=' + item.slug"
          >Start free trial <span aria-hidden="true">→</span></a
        >
        <a class="btn large" href="#included">See included apps</a>
      </div>
    </header>
    <div class="wrap industry-flow">
      <section v-for="(step, index) in item.steps" :key="step.app">
        <div>
          <div class="industry-step">
            <Tile :id="step.app" :name="step.name" :size="36" /> {{ step.name }}
          </div>
          <h2>{{ step.title }}</h2>
          <p>{{ step.text }}</p>
        </div>
        <figure>
          <a
            :href="step.path"
            target="_blank"
            rel="noopener"
            :aria-label="'Open full-size ' + step.name + ' screenshot'"
          >
            <img
              :src="step.path"
              :alt="step.name + ' — ' + step.title"
              :loading="index ? 'lazy' : 'eager'"
            />
          </a>
          <figcaption>{{ step.name }} with sample data</figcaption>
        </figure>
      </section>
    </div>
    <section id="included">
      <div class="wrap">
        <h2>Included apps</h2>
        <p>
          Every instance includes <a href="/apps/equipment/">Equipment</a> and HR for company assets
          and their holders. This selection adds the apps below to the
          <a href="/apps/">built-in apps</a>.
        </p>
        <div class="industry-apps">
          <a v-for="app in item.modules" :key="app.id" :href="app.href">
            <Tile :id="app.id" :name="app.name" :size="48" />
            <span
              ><strong>{{ app.name }}</strong
              >{{ app.tagline }}</span
            >
          </a>
        </div>
        <div v-if="signUp" class="industry-actions">
          <a class="btn primary large" target="_self" :href="'/app/?industry=' + item.slug"
            >Start free trial <span aria-hidden="true">→</span></a
          >
        </div>
        <p v-if="signUp">Use sample data only. Trial instances are deleted when the trial ends.</p>
        <a href="/industries/">Browse all industries →</a>
      </div>
    </section>
  </article>

  <div v-else class="wrap industry-directory">
    <header class="industry-heading">
      <h1>Choose your <em>industry</em></h1>
      <p>Explore a working day and start with the apps you need.</p>
      <div id="industry-filter" hidden>
        <input
          type="search"
          aria-label="Find an industry or app"
          placeholder="Search by industry or app"
        />
        <output aria-live="polite"></output>
      </div>
    </header>
    <section v-for="column in groups" :key="column.group">
      <h2>{{ column.group }}</h2>
      <ul>
        <li
          v-for="business in column.items"
          :key="business.slug"
          :data-apps="business.modules.map((a) => a.name).join(' ')"
        >
          <a :href="business.href"
            ><strong>{{ business.name }}</strong
            >{{ business.title }}</a
          >
        </li>
      </ul>
    </section>
  </div>
</template>
