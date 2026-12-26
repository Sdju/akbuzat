<script setup lang="ts">
defineProps<{
  justify?: "start" | "between" | "end";
  gap?: 1 | 2 | 3 | 4;
  wrap?: boolean;
}>();
</script>

<template>
  <div
    class="ui-inline"
    :class="[justify ?? 'start', { wrap }]"
    :style="{ gap: `var(--sp-${gap ?? 2})` }"
  >
    <slot />
  </div>
</template>

<style scoped>
.ui-inline {
  display: flex;
  align-items: center;
  min-width: 0;
}
.between {
  justify-content: space-between;
}
.end {
  justify-content: flex-end;
}
.wrap {
  flex-wrap: wrap;
}
</style>
