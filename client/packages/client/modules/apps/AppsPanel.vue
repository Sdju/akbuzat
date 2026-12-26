<script setup lang="ts">
import { onBeforeUnmount, onMounted, reactive, ref } from "vue";
import type { AppStatus } from "@akbuzat/core/modules/protocol/index.ts";
import { formatRemainingMs } from "../../common/format.ts";
import {
  holdAppLease,
  listAppsWithStatus,
  releaseAppLease,
  renewAppLease,
  startApp,
  stopApp,
} from "../operator-api/index.ts";
import { UiBadge } from "../ui/UiBadge/index.ts";
import { UiButton } from "../ui/UiButton/index.ts";
import { UiCard } from "../ui/UiCard/index.ts";
import { UiControl } from "../ui/UiControl/index.ts";
import { UiField } from "../ui/UiField/index.ts";
import { UiHeading } from "../ui/UiHeading/index.ts";
import { UiHint } from "../ui/UiHint/index.ts";
import { UiInline } from "../ui/UiInline/index.ts";
import { UiMessage } from "../ui/UiMessage/index.ts";
import { UiSpinner } from "../ui/UiSpinner/index.ts";
import { UiStatusDot } from "../ui/UiStatusDot/index.ts";
import { useCommands } from "../ui/commands/index.ts";
import { AppIcon } from "../ui/icons/index.ts";

const apps = ref<AppStatus[]>([]);
const loading = ref(true);
const refreshing = ref(false);
const busyId = ref<string | null>(null);
const error = ref("");
const leaseDrafts = reactive<Record<string, { reason: string; ttl: string }>>({});
let pollTimer: ReturnType<typeof setInterval> | undefined;

const commands = useCommands();

function draftOf(appId: string) {
  if (!leaseDrafts[appId]) {
    leaseDrafts[appId] = { reason: "Операторское удержание", ttl: "60" };
  }
  return leaseDrafts[appId]!;
}

async function refresh(silent = false) {
  if (!silent) refreshing.value = true;
  try {
    apps.value = await listAppsWithStatus();
    error.value = "";
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err);
  } finally {
    loading.value = false;
    refreshing.value = false;
  }
}

async function handleStart(id: string) {
  busyId.value = id;
  error.value = "";
  try {
    await startApp(id);
    await refresh(true);
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err);
  } finally {
    busyId.value = null;
  }
}

async function handleStop(id: string) {
  busyId.value = id;
  error.value = "";
  try {
    await stopApp(id);
    await refresh(true);
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err);
  } finally {
    busyId.value = null;
  }
}

async function handleHold(appId: string) {
  const draft = draftOf(appId);
  const ttl = Number(draft.ttl) || 60;
  busyId.value = `hold:${appId}`;
  error.value = "";
  try {
    await holdAppLease(appId, draft.reason.trim() || "Hold", Math.min(3600, Math.max(1, ttl)));
    await refresh(true);
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err);
  } finally {
    busyId.value = null;
  }
}

async function handleRenew(appId: string, leaseId: string) {
  busyId.value = `renew:${leaseId}`;
  try {
    await renewAppLease(appId, leaseId);
    await refresh(true);
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err);
  } finally {
    busyId.value = null;
  }
}

async function handleRelease(appId: string, leaseId: string) {
  busyId.value = `release:${leaseId}`;
  try {
    await releaseAppLease(appId, leaseId);
    await refresh(true);
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err);
  } finally {
    busyId.value = null;
  }
}

commands.register({
  id: "operator.apps.refresh",
  title: "Обновить список приложений",
  run: () => refresh(),
});

onMounted(() => {
  void refresh();
  pollTimer = setInterval(() => void refresh(true), 4_000);
});

onBeforeUnmount(() => {
  if (pollTimer) clearInterval(pollTimer);
});
</script>

<template>
  <section class="panel-stack">
    <UiInline justify="between" wrap>
      <div>
        <UiHeading as="h1" size="lg">Приложения и удержания</UiHeading>
        <UiHint>Управление экземплярами из akbuzat.toml и активными lifecycle-удержаниями.</UiHint>
      </div>
      <UiButton size="sm" :busy="refreshing" @click="refresh()">
        <AppIcon name="refresh-cw" />
        <span>Обновить</span>
      </UiButton>
    </UiInline>

    <UiMessage v-if="error" tone="danger">{{ error }}</UiMessage>
    <UiSpinner v-if="loading" label="Загрузка приложений…" />

    <UiCard v-else-if="!apps.length">
      <UiHint>Нет зарегистрированных приложений или демон не подключён.</UiHint>
    </UiCard>

    <div v-else class="apps-grid">
      <UiCard v-for="app in apps" :key="app.id">
        <UiInline justify="between" wrap>
          <UiInline :gap="2">
            <UiStatusDot :tone="app.running ? 'success' : 'muted'" :size="9" />
            <UiHeading as="h2" size="md">{{ app.id }}</UiHeading>
            <UiBadge :tone="app.running ? 'success' : 'neutral'">
              {{ app.running ? "Запущено" : "Остановлено" }}
            </UiBadge>
          </UiInline>

          <UiInline :gap="2" wrap>
            <UiButton
              size="sm"
              appearance="quiet"
              :href="`https://${app.id}.ak.localhost:8443/`"
              title="Открыть через Caddy"
            >
              <AppIcon name="external-link" />
              <span>Открыть</span>
            </UiButton>
            <UiButton
              v-if="!app.running"
              size="sm"
              appearance="solid"
              tone="accent"
              :busy="busyId === app.id"
              @click="handleStart(app.id)"
            >
              <AppIcon name="play" />
              <span>Запустить</span>
            </UiButton>
            <UiButton
              v-else
              size="sm"
              tone="danger"
              :busy="busyId === app.id"
              @click="handleStop(app.id)"
            >
              <AppIcon name="square" />
              <span>Остановить</span>
            </UiButton>
          </UiInline>
        </UiInline>

        <div class="leases-section">
          <div class="leases-header">
            <span class="section-label">Удержания ({{ app.leases?.length ?? 0 }})</span>
          </div>

          <div v-if="app.leases?.length" class="lease-list">
            <div v-for="lease in app.leases" :key="lease.id" class="lease-row">
              <div class="lease-meta">
                <span class="lease-reason">{{ lease.reason }}</span>
                <span class="lease-sub">
                  TTL {{ lease.ttl }}с · осталось {{ formatRemainingMs(lease.remainingMs) }}
                </span>
              </div>
              <UiInline :gap="1">
                <UiButton
                  size="sm"
                  appearance="quiet"
                  :busy="busyId === `renew:${lease.id}`"
                  @click="handleRenew(app.id, lease.id)"
                >
                  Продлить
                </UiButton>
                <UiButton
                  size="sm"
                  appearance="quiet"
                  tone="danger"
                  :busy="busyId === `release:${lease.id}`"
                  @click="handleRelease(app.id, lease.id)"
                >
                  Снять
                </UiButton>
              </UiInline>
            </div>
          </div>
          <UiHint v-else>Активных удержаний нет.</UiHint>

          <form v-if="app.running" class="hold-form" @submit.prevent="handleHold(app.id)">
            <UiField label="Причина удержания">
              <UiControl v-model="draftOf(app.id).reason" placeholder="Например: Сборка проекта" />
            </UiField>
            <UiField label="TTL (сек)">
              <UiControl v-model="draftOf(app.id).ttl" type="number" min="1" max="3600" mono />
            </UiField>
            <div class="hold-submit">
              <UiButton type="submit" size="sm" :busy="busyId === `hold:${app.id}`">
                <AppIcon name="lock" />
                <span>Удержать</span>
              </UiButton>
            </div>
          </form>
        </div>
      </UiCard>
    </div>
  </section>
</template>

<style scoped>
.panel-stack {
  display: grid;
  gap: var(--sp-4);
}
.apps-grid {
  display: grid;
  gap: var(--sp-3);
}
.leases-section {
  display: grid;
  gap: var(--sp-2);
  padding-top: var(--sp-2);
  border-top: 1px solid var(--line);
}
.section-label {
  color: var(--muted);
  font-size: var(--fs-2xs);
  letter-spacing: var(--track-label);
  text-transform: uppercase;
}
.lease-list {
  display: grid;
  gap: var(--sp-2);
}
.lease-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--sp-2);
  padding: var(--sp-2) var(--sp-3);
  border: 1px solid var(--line);
  border-radius: var(--r-md);
  background: var(--bg-sunken);
  flex-wrap: wrap;
}
.lease-meta {
  display: grid;
  gap: 2px;
}
.lease-reason {
  color: var(--text);
  font-size: var(--fs-xs);
}
.lease-sub {
  color: var(--muted);
  font-size: var(--fs-2xs);
  font-family: var(--mono);
}
.hold-form {
  display: grid;
  grid-template-columns: 1fr 110px auto;
  gap: var(--sp-2);
  align-items: end;
  padding-top: var(--sp-2);
}
.hold-submit {
  display: flex;
}
@media (max-width: 680px) {
  .hold-form {
    grid-template-columns: 1fr;
  }
}
</style>
