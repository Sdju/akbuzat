<script setup lang="ts">
import { computed } from "vue";
import { UiSpinner } from "../UiSpinner/index.ts";

const props = withDefaults(
  defineProps<{
    appearance?: "outline" | "solid" | "quiet";
    tone?: "neutral" | "muted" | "danger" | "accent";
    shape?: "rect" | "icon" | "pill";
    size?: "sm" | "md";
    busy?: boolean;
    active?: boolean;
    disabled?: boolean;
    type?: "button" | "submit" | "reset";
    href?: string;
  }>(),
  { shape: "rect", size: "md", busy: undefined, type: "button" },
);

const tag = computed(() => (props.href ? "a" : "button"));
const appearance = computed(
  () => props.appearance ?? (props.shape === "icon" ? "quiet" : "outline"),
);
const tone = computed(() => props.tone ?? (props.shape === "icon" ? "muted" : "neutral"));
</script>

<template>
  <component
    :is="tag"
    class="btn"
    :class="[appearance, tone, shape, size, { active, 'busy-capable': busy !== undefined }]"
    :href="href"
    :target="href ? '_blank' : undefined"
    :rel="href ? 'noopener noreferrer' : undefined"
    :aria-busy="busy || undefined"
    :disabled="href ? undefined : disabled || busy"
    :type="href ? undefined : type"
  >
    <span v-if="busy !== undefined" class="button-content" :class="{ pending: busy }">
      <slot />
    </span>
    <slot v-else />
    <span v-if="busy" class="button-spinner">
      <UiSpinner />
    </span>
  </component>
</template>

<style scoped>
.btn {
  --button-color: var(--text);
  --button-fill: var(--text);
  --button-border-hover: var(--line-strong);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 6px;
  cursor: pointer;
  min-height: var(--control-h);
  background: none;
  border: 1px solid var(--line);
  border-radius: var(--r-sm);
  padding: 0 var(--sp-3);
  color: var(--button-color);
  font-size: var(--fs-xs);
  white-space: nowrap;
  transition:
    border-color var(--t-fast),
    background var(--t-fast),
    color var(--t-fast);
}
.muted {
  --button-color: var(--muted);
}
.accent {
  --button-color: var(--accent);
  --button-fill: var(--accent);
  --button-border-hover: var(--accent);
}
.danger {
  --button-color: var(--err);
  --button-fill: var(--err);
  --button-border-hover: var(--err);
}
.btn:hover:not(:disabled) {
  border-color: var(--button-border-hover);
  background: var(--hover);
  color: var(--text);
}
.danger:hover:not(:disabled) {
  color: var(--err);
}
.btn:active:not(:disabled) {
  background: var(--active);
}
.btn.sm {
  min-height: var(--control-h-sm);
  padding: 0 10px;
}
.quiet,
.quiet:hover:not(:disabled) {
  border-color: transparent;
}
.btn.solid {
  background: var(--button-fill);
  border-color: var(--button-fill);
  color: var(--bg);
}
.btn.solid:hover:not(:disabled) {
  opacity: 0.9;
  color: var(--bg);
}
.btn.icon {
  width: var(--control-h);
  padding: 0;
}
.btn.icon.sm {
  width: var(--control-h-sm);
}
.btn.pill {
  min-height: 0;
  padding: var(--sp-1) var(--sp-3);
  border-radius: var(--r-full);
}
.btn.active {
  background: var(--active);
  border-color: var(--line-strong);
  color: var(--text);
}
.btn:disabled {
  opacity: 0.45;
  pointer-events: none;
}
.busy-capable {
  position: relative;
}
.button-content {
  display: inline-flex;
  align-items: center;
  gap: inherit;
}
.button-content.pending {
  opacity: 0;
}
.button-spinner {
  position: absolute;
  inset: 0;
  display: flex;
  align-items: center;
  justify-content: center;
  pointer-events: none;
}
</style>
