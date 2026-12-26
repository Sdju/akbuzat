<script setup lang="ts">
import { computed } from "vue";

const props = defineProps<{ value: unknown }>();
const formatted = computed(() => {
  try {
    return JSON.stringify(props.value, null, 2);
  } catch {
    return String(props.value);
  }
});
</script>

<template>
  <pre class="ui-json"><code>{{ formatted }}</code></pre>
</template>

<style scoped>
.ui-json {
  margin: 0;
  padding: var(--sp-3);
  border: 1px solid var(--line);
  border-radius: var(--r-md);
  background: var(--bg-sunken);
  color: var(--text-2);
  font-family: var(--mono);
  font-size: var(--fs-xs);
  line-height: 1.5;
  overflow: auto;
  max-height: 360px;
}
</style>
