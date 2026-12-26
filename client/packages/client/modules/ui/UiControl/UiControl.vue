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
  background: var(--bg-sunken);
  color: var(--text);
  font-size: var(--fs-sm);
}
.mono {
  font-family: var(--mono);
  font-size: var(--fs-xs);
}
</style>
