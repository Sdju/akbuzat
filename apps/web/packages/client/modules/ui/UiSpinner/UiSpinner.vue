<script setup lang="ts">
defineProps<{ label?: string }>();
</script>

<template>
  <span class="ui-spinner" role="status" :aria-label="label || 'Загрузка'">
    <span class="ring" aria-hidden="true" />
    <span v-if="label" class="label">{{ label }}</span>
  </span>
</template>

<style scoped>
.ui-spinner {
  display: inline-flex;
  align-items: center;
  gap: var(--sp-2);
  color: var(--muted);
  font-size: var(--fs-xs);
}
.ring {
  width: 14px;
  height: 14px;
  border: 2px solid var(--line-strong);
  border-top-color: var(--accent);
  border-radius: 50%;
  animation: spin 0.7s linear infinite;
}
@keyframes spin {
  to {
    transform: rotate(360deg);
  }
}
</style>
