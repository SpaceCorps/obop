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
const included = apps.filter((a) => a.builtin).length;
const barHeight = (rows: (typeof examples)[number]["rows"], value: unknown) =>
  (Number(value) / Math.max(1, ...rows.map((row) => Number(row[1])))) * 100 + "%";
</script>
<template>
  <div class="picker">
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
            :class="sample.info ? ['app', sample.info.builtin ? 'live' : 'market'] : 'build-app'"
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
                : item.info.builtin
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
          <div :class="'preview-' + item.kind">
            <div v-for="(row, i) in item.rows" :key="i">
              <template v-if="item.kind === 'board'">
                <span>{{ row[0] }}</span>
                <div v-for="(card, j) in row.slice(1)" :key="j">
                  {{ card[0] }}<small>{{ card[1] }}</small>
                </div>
              </template>
              <template v-else-if="item.kind === 'bars'">
                <span>{{ row[1] }}</span
                ><i :style="{ blockSize: barHeight(item.rows, row[1]) }"></i
                ><span>{{ row[0] }}</span>
              </template>
              <pre v-else-if="item.kind === 'code'">{{ row[0] }}</pre>
              <template v-else
                ><span v-for="(value, j) in row" :key="j">{{ value }}</span></template
              >
            </div>
          </div>
        </div>
      </div>
    </div>
  </div>
</template>
