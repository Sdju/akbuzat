<script setup lang="ts">
import { computed } from "vue";
import { resolveIcon } from "./registry.ts";

const props = defineProps<{
  name: string;
  label?: string;
}>();

const icon = computed(() => resolveIcon(props.name));
</script>

<template>
  <component
    :is="icon"
    class="app-icon"
    :aria-hidden="label ? undefined : 'true'"
    :role="label ? 'img' : undefined"
    :aria-label="label"
  />
</template>

<style scoped>
.app-icon {
  width: 15px;
  height: 15px;
  flex-shrink: 0;
  pointer-events: none;
}
</style>
