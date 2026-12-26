<script setup lang="ts">
import { computed, useId } from "vue";

const props = defineProps<{
  label: string;
  hint?: string;
  error?: string;
  required?: boolean;
}>();

const id = useId();
const control = computed(() => ({
  id,
  required: props.required || undefined,
  "aria-invalid": props.error ? true : undefined,
}));
</script>

<template>
  <div class="ui-field">
    <label class="field-label" :for="id">
      {{ label }}<span v-if="required" class="req"> *</span>
    </label>
    <slot :control="control" />
    <span v-if="hint" class="field-hint">{{ hint }}</span>
    <span v-if="error" class="field-error">{{ error }}</span>
  </div>
</template>

<style scoped>
.ui-field {
  display: grid;
  gap: 6px;
  min-width: 0;
}
.field-label {
  color: var(--muted);
  font-size: var(--fs-2xs);
  letter-spacing: var(--track-label);
  text-transform: uppercase;
}
.req {
  color: var(--accent);
}
.field-hint,
.field-error {
  font-size: var(--fs-2xs);
  overflow-wrap: anywhere;
}
.field-hint {
  color: var(--muted);
}
.field-error {
  color: var(--err);
}
</style>
