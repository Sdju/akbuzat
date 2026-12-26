<script setup lang="ts">
defineProps<{ as?: "p" | "span" | "div" }>();
</script>

<template>
  <component :is="as ?? 'p'" class="ui-hint">
    <slot />
  </component>
</template>

<style scoped>
.ui-hint {
  margin: 0;
  color: var(--muted);
  font-size: var(--fs-xs);
  line-height: var(--lh);
}
</style>
