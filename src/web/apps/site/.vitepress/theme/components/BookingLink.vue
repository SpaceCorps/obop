<script setup lang="ts">
import { BOOKING_URL } from "../../../data/booking.ts";
import { useSite } from "../composables.ts";
import Icon from "./Icon.vue";

const { m } = useSite();
</script>

<template>
  <span class="booking">
    <a class="btn primary" :href="BOOKING_URL" rel="noreferrer">
      <Icon name="calendar" :size="19" />
      <span>{{ m.pricing.onPremCta }}</span>
    </a>
    <small>Google Calendar</small>
  </span>
</template>

<style scoped>
.booking {
  display: inline-flex;
  flex-direction: column;
  align-items: center;
  gap: 0.4rem;
  max-inline-size: 100%;
}
.booking .btn {
  min-block-size: 2.75rem;
  padding-block: 0.65rem;
  max-inline-size: 100%;
  white-space: normal;
  text-align: center;
  text-decoration: none;
  overflow-wrap: anywhere;
}
.booking small {
  color: var(--text-muted);
  font-size: var(--text-sm);
  line-height: 1.4;
}
</style>
