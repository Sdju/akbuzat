<script setup lang="ts">
withDefaults(
  defineProps<{
    as?: "input" | "textarea" | "select";
    modelValue?: string | number;
    mono?: boolean;
  }>(),
  { as: "input" },
);

const emit = defineEmits<{ "update:modelValue": [value: string] }>();

function onInput(event: Event) {
  const target = event.target as HTMLInputElement | HTMLTextAreaElement | HTMLSelectElement;
  emit("update:modelValue", target.value);
}
</script>

<template>
  <component
    :is="as"
    class="ui-control"
    :class="{ mono }"
    :value="modelValue"
    @input="onInput"
    @change="onInput"
  >
    <slot />
  </component>
</template>

<style scoped>
.ui-control {
  min-width: 0;
  background: var(--bg-sunken);
  color: var(--text);
  font-size: var(--fs-sm);
}
input.ui-control,
select.ui-control {
  min-height: var(--control-h);
}
textarea.ui-control {
  line-height: 1.5;
}
.ui-control[aria-invalid="true"] {
  border-color: var(--err);
}
.ui-control:disabled {
  opacity: 0.55;
  cursor: not-allowed;
}
.mono {
  font-family: var(--mono);
  font-size: var(--fs-xs);
}
</style>
