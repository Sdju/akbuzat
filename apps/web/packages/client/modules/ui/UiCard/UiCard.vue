<script setup lang="ts">
defineProps<{
  as?: "section" | "div" | "article" | "li";
  tone?: "neutral" | "warning" | "danger";
  density?: "regular" | "compact";
}>();
</script>

<template>
  <component
    :is="as ?? 'section'"
    class="ui-card"
    :class="[tone ?? 'neutral', density ?? 'regular']"
  >
    <slot />
  </component>
</template>

<style scoped>
.ui-card {
  display: grid;
  gap: var(--sp-3);
  min-width: 0;
  padding: var(--sp-4);
  border: 1px solid var(--line);
  border-radius: var(--r-lg);
  background: var(--bg-2);
}
.compact {
  gap: var(--sp-2);
  padding: var(--sp-3);
}
.warning {
  border-color: color-mix(in srgb, var(--warn) 42%, var(--bg-2));
  background: color-mix(in srgb, var(--warn) 7%, var(--bg-2));
}
.danger {
  border-color: color-mix(in srgb, var(--err) 48%, var(--bg-2));
  background: color-mix(in srgb, var(--err) 7%, var(--bg-2));
}
</style>
