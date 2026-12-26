<script setup lang="ts">
import { THEME_LABELS } from "@akbuzat/core/modules/theme/index.ts";
import { UiButton } from "../ui/UiButton/index.ts";
import { AppIcon } from "../ui/icons/index.ts";
import { useTheme } from "./store.ts";

const { theme, cycleTheme } = useTheme();
</script>

<template>
  <UiButton
    size="sm"
    appearance="quiet"
    tone="muted"
    :title="`Тема: ${THEME_LABELS[theme]}`"
    @click="cycleTheme"
  >
    <AppIcon name="sun-moon" />
    <span>{{ THEME_LABELS[theme] }}</span>
  </UiButton>
</template>
