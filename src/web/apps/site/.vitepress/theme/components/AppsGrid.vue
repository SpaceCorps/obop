<script setup lang="ts">
import apps from "../../../.generated/apps.json";
import examples from "../../../data/home-examples.json";
import { useSite } from "../composables.ts";
const { m, href } = useSite();
const groups = [
  [["included", "Comes with obop"]],
  [
    ["customers", "Customers"],
    ["finance", "Finance"],
  ],
  [["operations", "Operations"]],
  [
    ["people", "People and projects"],
    ["custom", "Your own"],
  ],
  [["content", "Content and documents"]],
] as const;
const samples = examples.map((example) => {
  const info = apps.find((a) => a.id === example.id);
  if (!info && example.id !== "custom") throw new Error("Missing app " + example.id);
  return {
    ...example,
    name: info?.name ?? "Build an app",
    to: info ? "/apps/" + info.slug + "/" : "/marketplace/",
    info,
  };
});
const included = samples.filter((a) => a.group === "included").length;
</script>
<template>
  <!-- The example picker owns these clicks, including in the VitePress preview. -->
  <div class="picker vp-raw">
    <fieldset>
      <legend class="sr-only">{{ m.apps.filterLabel }}</legend>
      <template
        v-for="[key, label] in [
          ['all', m.apps.all],
          ['live', m.apps.available],
          ['market', m.apps.marketplace],
        ]"
        :key="key"
      >
        <input :id="'st-' + key" type="radio" name="st" :checked="key === 'all'" />
        <label :for="'st-' + key"
          >{{ label }}
          {{
            key === "all" ? apps.length : key === "live" ? included : apps.length - included
          }}</label
        >
      </template>
    </fieldset>
    <div class="picker-columns" lang="en">
      <div v-for="column in groups" :key="column[0][0]">
        <div
          v-for="[group, label] in column"
          :key="group"
          :class="['picker-group', group === 'included' ? 'builtin' : 'optional']"
        >
          <h3>{{ label }}</h3>
          <a
            v-for="sample in samples.filter((item) => item.group === group)"
            :key="sample.id"
            :class="
              sample.info ? ['app', sample.group === 'included' ? 'live' : 'market'] : 'build-app'
            "
            :href="href(sample.to)"
            :data-sample="sample.id"
          >
            <svg
              viewBox="0 0 24 24"
              width="21"
              height="21"
              fill="none"
              stroke="currentColor"
              stroke-width="1.45"
              stroke-linecap="round"
              stroke-linejoin="round"
              aria-hidden="true"
            >
              <path :d="sample.icon" />
            </svg>
            <span>{{ sample.name }}</span>
          </a>
        </div>
      </div>
    </div>
    <dialog class="app-zoom" aria-label="App preview">
      <form method="dialog"><button class="btn primary" aria-label="Close preview">×</button></form>
    </dialog>
    <div id="examples" aria-live="polite" lang="en">
      <div
        v-for="item in samples"
        :key="item.id"
        class="sample"
        :data-group="item.group"
        :data-example="item.id"
        :hidden="item.id !== 'crm'"
      >
        <div class="sample-description">
          <svg
            viewBox="0 0 24 24"
            width="40"
            height="40"
            fill="none"
            stroke="currentColor"
            stroke-width="1.1"
            stroke-linecap="round"
            stroke-linejoin="round"
            aria-hidden="true"
          >
            <path :d="item.icon" />
          </svg>
          <h3>{{ item.name }}</h3>
          <p>{{ item.info?.tagline ?? "Describe it in one file and upload it from Customize." }}</p>
          <p>
            {{
              !item.info
                ? "Add it from Customize"
                : item.group === "included"
                  ? "Comes with obop"
                  : "Add it from the marketplace"
            }}
          </p>
          <a :href="href(item.to)">Explore {{ item.info?.name ?? "the marketplace" }} →</a>
        </div>
        <div class="sample-window">
          <div class="sample-title">
            <span>{{ item.title }}</span
            ><small>Sample data</small>
          </div>
          <button
            type="button"
            class="enlarge"
            :aria-label="'Enlarge ' + item.name"
            aria-haspopup="dialog"
          >
            <img
              :src="'/pictures/apps/' + item.id + '.png'"
              :alt="item.name + ' — ' + item.title"
              loading="lazy"
              width="1190"
              height="690"
            />
          </button>
        </div>
      </div>
    </div>
  </div>
</template>
