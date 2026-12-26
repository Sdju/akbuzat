<script setup lang="ts">
import { computed, ref } from "vue";
import { AppIcon } from "../icons/index.ts";

const props = defineProps<{ value: unknown }>();
const copied = ref(false);

const formatted = computed(() => {
  try {
    return JSON.stringify(props.value, null, 2);
  } catch {
    return String(props.value);
  }
});

async function copy() {
  try {
    await navigator.clipboard.writeText(formatted.value);
    copied.value = true;
    setTimeout(() => {
      copied.value = false;
    }, 1500);
  } catch {
    /* clipboard unavailable */
  }
}
</script>

<template>
  <div class="ui-json-wrap">
    <button
      type="button"
      class="copy-btn"
      :title="copied ? 'Скопировано' : 'Скопировать JSON'"
      @click="copy"
    >
      <AppIcon :name="copied ? 'check' : 'copy'" />
      <span>{{ copied ? "Скопировано" : "Копировать" }}</span>
    </button>
    <pre class="ui-json"><code>{{ formatted }}</code></pre>
  </div>
</template>

<style scoped>
.ui-json-wrap {
  position: relative;
  min-width: 0;
}
.copy-btn {
  position: absolute;
  top: var(--sp-2);
  right: var(--sp-2);
  display: inline-flex;
  align-items: center;
  gap: 4px;
  padding: 3px 8px;
  border-radius: var(--r-sm);
  border: 1px solid var(--line);
  background: var(--bg-2);
  color: var(--muted);
  font-size: var(--fs-2xs);
  transition:
    border-color var(--t-fast),
    color var(--t-fast);
}
.copy-btn:hover {
  border-color: var(--line-strong);
  color: var(--text);
}
.ui-json {
  margin: 0;
  padding: var(--sp-3);
  padding-right: 104px;
  border: 1px solid var(--line);
  border-radius: var(--r-md);
  background: var(--bg-sunken);
  color: var(--text-2);
  font-family: var(--mono);
  font-size: var(--fs-xs);
  line-height: 1.5;
  overflow: auto;
  max-height: 380px;
}
</style>
