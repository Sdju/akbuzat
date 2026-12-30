<script setup lang="ts">
import type { AppMetrics } from "@akbuzat/core/modules/protocol/index.ts";
import { UiHint } from "../ui/UiHint/index.ts";

defineProps<{
  metrics: AppMetrics;
}>();

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MiB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GiB`;
}
</script>

<template>
  <UiHint>
    CPU:
    <code>{{ metrics.cpuPercent !== null ? `${metrics.cpuPercent.toFixed(1)}%` : "…" }}</code>
    <span v-if="metrics.memoryBytes !== null">
      · RAM: <code>{{ formatBytes(metrics.memoryBytes) }}</code>
    </span>
    <span v-if="metrics.processCount !== null">
      · процессов: <code>{{ metrics.processCount }}</code>
    </span>
  </UiHint>
</template>
