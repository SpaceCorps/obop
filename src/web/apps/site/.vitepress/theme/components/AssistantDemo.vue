<script setup lang="ts">
defineProps<{ controls?: boolean }>();
const levels = [
  {
    name: "Read only",
    text: "It answers questions. It cannot change anything.",
    reply: "I can only read at this level, so I haven’t added a lead.",
    status: "Not added",
  },
  {
    name: "Read and draft",
    text: "It creates and edits records. It cannot confirm, send, pay or delete.",
    reply: "The lead is in CRM, ready for you to review.",
    status: "Added",
  },
  {
    name: "Assistant",
    text: "Every change waits for a person. This is where you start.",
    reply: "I’ve prepared the lead. It will be added when you approve it.",
    status: "Waiting for you",
  },
  {
    name: "Full",
    text: "Records are created at once. Bigger steps, such as confirming an order, still wait.",
    reply: "I’ve added the lead to CRM. I’ll ask before confirming an order.",
    status: "Added",
  },
];
</script>
<template>
  <div
    v-if="controls"
    class="demo-levels"
    role="group"
    aria-label="Assistant permissions"
    lang="en"
  >
    <button
      v-for="(level, i) in levels"
      :key="level.name"
      type="button"
      disabled
      :aria-pressed="i === 2"
      :data-reply="level.reply"
      :data-status="level.status"
    >
      <span
        >{{ level.name }}<small>{{ level.text }}</small></span
      >
    </button>
  </div>
  <div v-else class="demo-chat" lang="en">
    <p>Add a lead for a café that wants new counters.</p>
    <p aria-live="polite" data-reply>{{ levels[2]?.reply }}</p>
    <div>
      <div class="demo-state">
        <span>New lead for café counters</span
        ><small aria-live="polite">{{ levels[2]?.status }}</small>
      </div>
      <div class="demo-actions">
        <button class="btn primary" type="button" data-choice="approve">Approve</button>
        <button class="btn" type="button" data-choice="decline">Decline</button>
        <button class="btn" type="button" data-choice="reset" hidden>Try again</button>
      </div>
    </div>
  </div>
</template>
