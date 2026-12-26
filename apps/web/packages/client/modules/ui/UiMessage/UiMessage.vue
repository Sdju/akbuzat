<script setup lang="ts">
defineProps<{
  tone?: "info" | "success" | "warning" | "danger";
}>();
</script>

<template>
  <div class="ui-message" :class="tone ?? 'info'">
    <slot />
  </div>
</template>

<style scoped>
.ui-message {
  padding: var(--sp-2) var(--sp-3);
  border-radius: var(--r-md);
  border: 1px solid var(--line);
  font-size: var(--fs-xs);
  line-height: var(--lh);
  overflow-wrap: anywhere;
}
.info {
  border-color: color-mix(in srgb, var(--info) 40%, var(--bg-2));
  background: color-mix(in srgb, var(--info) 9%, var(--bg-2));
  color: var(--text);
}
.success {
  border-color: color-mix(in srgb, var(--run) 40%, var(--bg-2));
  background: color-mix(in srgb, var(--run) 9%, var(--bg-2));
  color: var(--run);
}
.warning {
  border-color: color-mix(in srgb, var(--warn) 45%, var(--bg-2));
  background: color-mix(in srgb, var(--warn) 10%, var(--bg-2));
  color: var(--warn);
}
.danger {
  border-color: color-mix(in srgb, var(--err) 45%, var(--bg-2));
  background: color-mix(in srgb, var(--err) 10%, var(--bg-2));
  color: var(--err);
}
</style>
