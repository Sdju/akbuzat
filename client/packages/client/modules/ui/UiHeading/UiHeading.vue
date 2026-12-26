<script setup lang="ts">
defineProps<{
  as?: "h1" | "h2" | "h3" | "h4";
  size?: "sm" | "md" | "lg" | "xl";
}>();
</script>

<template>
  <component :is="as ?? 'h2'" class="ui-heading" :class="size ?? 'md'">
    <slot />
  </component>
</template>

<style scoped>
.ui-heading {
  margin: 0;
  color: var(--text);
  font-weight: 600;
  line-height: 1.25;
}
.sm {
  font-size: var(--fs-sm);
}
.md {
  font-size: var(--fs-md);
}
.lg {
  font-size: var(--fs-lg);
}
.xl {
  font-size: var(--fs-xl);
}
</style>
