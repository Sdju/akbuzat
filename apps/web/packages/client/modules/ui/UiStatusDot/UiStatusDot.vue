<script setup lang="ts">
defineProps<{
  tone?: "success" | "danger" | "warning" | "muted";
  size?: number;
}>();
</script>

<template>
  <span
    class="ui-dot"
    :class="tone ?? 'muted'"
    :style="{ width: `${size ?? 8}px`, height: `${size ?? 8}px` }"
  />
</template>

<style scoped>
.ui-dot {
  display: inline-block;
  flex-shrink: 0;
  border-radius: 50%;
}
.success {
  background: var(--run);
}
.danger {
  background: var(--err);
}
.warning {
  background: var(--warn);
}
.muted {
  background: var(--faint);
}
</style>
