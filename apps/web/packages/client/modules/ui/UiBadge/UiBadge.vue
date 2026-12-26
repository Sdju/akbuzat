<script setup lang="ts">
defineProps<{
  tone?: "neutral" | "accent" | "success" | "danger" | "info";
  mono?: boolean;
}>();
</script>

<template>
  <span class="ui-badge" :class="[tone ?? 'neutral', { mono }]">
    <slot />
  </span>
</template>

<style scoped>
.ui-badge {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  padding: 2px 8px;
  border-radius: var(--r-full);
  border: 1px solid var(--line);
  background: var(--bg-3);
  color: var(--text-2);
  font-size: var(--fs-2xs);
  line-height: 1.4;
}
.mono {
  font-family: var(--mono);
}
.accent {
  border-color: color-mix(in srgb, var(--accent) 45%, var(--bg-3));
  color: var(--accent);
}
.success {
  border-color: color-mix(in srgb, var(--run) 45%, var(--bg-3));
  color: var(--run);
}
.danger {
  border-color: color-mix(in srgb, var(--err) 45%, var(--bg-3));
  color: var(--err);
}
.info {
  border-color: color-mix(in srgb, var(--info) 45%, var(--bg-3));
  color: var(--info);
}
</style>
