<script setup lang="ts">
import catalog from "../../../.generated/industries.json";
const groups = [...new Set(catalog.map((i) => i.group))].slice(0, 8).map((group) => ({
  group,
  items: catalog.filter((i) => i.group === group).slice(0, 6),
}));
</script>
<template>
  <details class="industry-menu" lang="en">
    <summary>Industries</summary>
    <div class="industry-panel">
      <div class="wrap industry-columns">
        <div v-for="column in groups" :key="column.group">
          <strong>{{ column.group }}</strong>
          <a v-for="item in column.items" :key="item.slug" :href="item.href">{{ item.name }}</a>
        </div>
      </div>
      <a class="industry-all" href="/industries/"
        >Browse all Industries <span aria-hidden="true">⟶</span></a
      >
    </div>
  </details>
</template>
