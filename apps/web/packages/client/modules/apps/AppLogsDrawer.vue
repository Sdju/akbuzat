<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref } from "vue";
import type { AppLogEntry } from "@akbuzat/core/modules/protocol/index.ts";
import {
  fetchAppLogs,
  subscribeOperatorEvents,
  type OperatorEventSubscription,
} from "../operator-api/index.ts";
import { UiBadge } from "../ui/UiBadge/index.ts";
import { UiButton } from "../ui/UiButton/index.ts";
import { UiHint } from "../ui/UiHint/index.ts";
import { UiInline } from "../ui/UiInline/index.ts";
import { AppIcon } from "../ui/icons/index.ts";

const props = defineProps<{
  appId: string;
}>();

const loading = ref(false);
const error = ref("");
const lines = ref<AppLogEntry[]>([]);
const live = ref(false);
let sub: OperatorEventSubscription | null = null;

function stopStream() {
  sub?.close();
  sub = null;
  live.value = false;
}

async function loadLogs() {
  loading.value = true;
  error.value = "";
  try {
    const res = await fetchAppLogs(props.appId, 200);
    lines.value = res.lines;
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err);
  } finally {
    loading.value = false;
  }
}

function startStream() {
  stopStream();
  sub = subscribeOperatorEvents([`apps.logs.${props.appId}`], {
    onReady() {
      live.value = true;
    },
    onMessage(ev) {
      const entry = ev.data as AppLogEntry | undefined;
      if (!entry || typeof entry.line !== "string") return;
      if (lines.value.some((l) => l.seq === entry.seq)) return;
      lines.value = [...lines.value.slice(-499), entry];
    },
    onError(msg) {
      live.value = false;
      error.value = msg;
    },
  });
}

onMounted(() => {
  void loadLogs().then(() => startStream());
});

onBeforeUnmount(() => {
  stopStream();
});
</script>

<template>
  <div class="logs-section">
    <UiInline justify="between" wrap>
      <UiInline :gap="2">
        <span class="section-label">Логи ({{ lines.length }})</span>
        <UiBadge v-if="live" tone="success">live</UiBadge>
      </UiInline>
      <UiButton size="sm" appearance="quiet" :busy="loading" @click="loadLogs">
        <AppIcon name="refresh-cw" />
        <span>Обновить</span>
      </UiButton>
    </UiInline>
    <UiHint v-if="error">{{ error }}</UiHint>
    <pre v-if="lines.length" class="logs-box"><span
      v-for="entry in lines"
      :key="entry.seq"
      class="log-line"
      :class="entry.stream"
    >{{ entry.line }}
</span></pre>
    <UiHint v-else>Логов пока нет.</UiHint>
  </div>
</template>

<style scoped>
.logs-section {
  display: grid;
  gap: var(--sp-2);
  padding-top: var(--sp-3);
  border-top: 1px solid var(--line);
}
.section-label {
  color: var(--muted);
  font-size: var(--fs-2xs);
  letter-spacing: var(--track-label);
  text-transform: uppercase;
}
.logs-box {
  margin: 0;
  padding: var(--sp-3);
  max-height: 260px;
  overflow: auto;
  border: 1px solid var(--line);
  border-radius: var(--r-md);
  background: var(--bg-sunken);
  font-family: var(--mono);
  font-size: var(--fs-2xs);
  line-height: 1.45;
  white-space: pre-wrap;
  word-break: break-word;
}
.log-line.stderr {
  color: var(--danger, #e5534b);
}
</style>
