<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from "vue";
import {
  AkbuzatRpcError,
  describeRpcError,
  type AppMetrics,
  type AppStatus,
  type AutostartStatus,
} from "@akbuzat/core/modules/protocol/index.ts";
import {
  addApp,
  fetchAppMetrics,
  fetchAutostartStatus,
  holdAppLease,
  listAppsWithStatus,
  listPermissions,
  savePermissions,
  type AppPermissions,
  releaseAppLease,
  reloadConfig,
  removeApp,
  renewAppLease,
  runAutostart,
  setAppAutostart,
  startApp,
  stopApp,
} from "../operator-api/index.ts";
import { UiButton } from "../ui/UiButton/index.ts";
import { UiCard } from "../ui/UiCard/index.ts";
import { UiHeading } from "../ui/UiHeading/index.ts";
import { UiHint } from "../ui/UiHint/index.ts";
import { UiInline } from "../ui/UiInline/index.ts";
import { UiMessage } from "../ui/UiMessage/index.ts";
import { UiSpinner } from "../ui/UiSpinner/index.ts";
import { useCommands } from "../ui/commands/index.ts";
import { AppIcon } from "../ui/icons/index.ts";
import AddAppForm from "./AddAppForm.vue";
import AppCard from "./AppCard.vue";

const permissions = ref<AppPermissions[]>([]);
const permissionsError = ref("");
async function refreshPermissions() {
  try {
    permissions.value = await listPermissions();
    permissionsError.value = "";
  } catch {
    permissions.value = [];
    permissionsError.value =
      "Не удалось проверить разрешения. Проверьте системное хранилище и grants.json.";
  }
}
const removed = computed(() => permissions.value.filter((row) => !row.launch));
async function revokeRemoved(row: AppPermissions) {
  if (!window.confirm(`Отозвать все права удалённого приложения «${row.id}»?`)) return;
  try {
    await savePermissions(row, []);
    await refreshPermissions();
  } catch (err) {
    error.value = formatErr(err);
  }
}
const apps = ref<AppStatus[]>([]);
const metricsById = ref<Record<string, AppMetrics>>({});
const autostartStatus = ref<AutostartStatus | null>(null);
const loading = ref(true);
const refreshing = ref(false);
const reloading = ref(false);
const runningBoot = ref(false);
const adding = ref(false);
const showAddForm = ref(false);
const busyId = ref<string | null>(null);
const error = ref("");
const notice = ref("");
let pollTimer: ReturnType<typeof setInterval> | undefined;

const commands = useCommands();

const runningCount = computed(() => apps.value.filter((a) => a.running).length);
const autostartCount = computed(() => apps.value.filter((a) => a.autostart).length);
const autostartFailed = computed(
  () =>
    autostartStatus.value?.apps.filter((a) => a.phase === "failed" || a.phase === "skipped") ?? [],
);
const totalLeases = computed(() =>
  apps.value.reduce((sum, app) => sum + (app.leases?.length ?? 0), 0),
);

function formatErr(err: unknown): string {
  if (err instanceof AkbuzatRpcError) return describeRpcError(err.code, err.message);
  return err instanceof Error ? err.message : String(err);
}

async function refresh(silent = false) {
  if (!silent) refreshing.value = true;
  try {
    const [list, boot] = await Promise.all([
      listAppsWithStatus(),
      fetchAutostartStatus().catch(() => null),
    ]);
    if (!silent || list.map((a) => a.id).join() !== apps.value.map((a) => a.id).join())
      await refreshPermissions();
    apps.value = list;
    autostartStatus.value = boot;
    const metricRows = await Promise.all(
      list
        .filter((a) => a.running && a.runtime !== "static")
        .map(async (a) => [a.id, await fetchAppMetrics(a.id).catch(() => null)] as const),
    );
    const nextMetrics: Record<string, AppMetrics> = {};
    for (const [id, m] of metricRows) {
      if (m) nextMetrics[id] = m;
    }
    metricsById.value = nextMetrics;
    error.value = "";
  } catch (err) {
    error.value = formatErr(err);
  } finally {
    loading.value = false;
    refreshing.value = false;
  }
}

async function handleRunAutostart() {
  runningBoot.value = true;
  error.value = "";
  notice.value = "";
  try {
    const res = await runAutostart(true);
    notice.value = res.started
      ? `Автозагрузка запущена для: ${res.queued.join(", ")}.`
      : `Автозагрузка не требуется (${res.reason ?? "нет приложений"}).`;
    await refresh(true);
  } catch (err) {
    error.value = formatErr(err);
  } finally {
    runningBoot.value = false;
  }
}

async function handleToggleAutostart(payload: { id: string; enabled: boolean }) {
  busyId.value = `autostart:${payload.id}`;
  error.value = "";
  notice.value = "";
  try {
    await setAppAutostart({ id: payload.id, enabled: payload.enabled, persist: true });
    notice.value = payload.enabled
      ? `«${payload.id}» добавлено в автозагрузку Akbuzat.`
      : `«${payload.id}» убрано из автозагрузки Akbuzat.`;
    await refresh(true);
  } catch (err) {
    error.value = formatErr(err);
  } finally {
    busyId.value = null;
  }
}

async function handleReload() {
  reloading.value = true;
  error.value = "";
  notice.value = "";
  try {
    const res = await reloadConfig();
    await refreshPermissions();
    notice.value = `Конфиг перезагружен (+${res.added.length}, ~${res.updated.length}, -${res.removed.length}).`;
    await refresh(true);
  } catch (err) {
    error.value = formatErr(err);
  } finally {
    reloading.value = false;
  }
}

async function handleAdd(payload: { id: string; config: Record<string, unknown> }) {
  adding.value = true;
  error.value = "";
  notice.value = "";
  try {
    await addApp(payload.config, true);
    showAddForm.value = false;
    notice.value = `Приложение «${payload.id}» добавлено и сохранено в akbuzat.toml.`;
    await refresh(true);
  } catch (err) {
    error.value = formatErr(err);
  } finally {
    adding.value = false;
  }
}

async function handleStart(id: string) {
  busyId.value = id;
  error.value = "";
  try {
    await startApp(id);
    await refresh(true);
  } catch (err) {
    error.value = formatErr(err);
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
    error.value = formatErr(err);
  } finally {
    busyId.value = null;
  }
}

async function handleRemove(id: string) {
  busyId.value = `remove:${id}`;
  error.value = "";
  notice.value = "";
  try {
    await removeApp(id, true);
    notice.value = `Приложение «${id}» удалено.`;
    await refresh(true);
  } catch (err) {
    error.value = formatErr(err);
  } finally {
    busyId.value = null;
  }
}

async function handleHold(payload: { appId: string; reason: string; ttl: number }) {
  busyId.value = `hold:${payload.appId}`;
  error.value = "";
  try {
    await holdAppLease(payload.appId, payload.reason, payload.ttl);
    await refresh(true);
  } catch (err) {
    error.value = formatErr(err);
  } finally {
    busyId.value = null;
  }
}

async function handleRenew(payload: { appId: string; leaseId: string }) {
  busyId.value = `renew:${payload.leaseId}`;
  error.value = "";
  try {
    await renewAppLease(payload.appId, payload.leaseId);
    await refresh(true);
  } catch (err) {
    error.value = formatErr(err);
  } finally {
    busyId.value = null;
  }
}

async function handleRelease(payload: { appId: string; leaseId: string }) {
  busyId.value = `release:${payload.leaseId}`;
  error.value = "";
  try {
    await releaseAppLease(payload.appId, payload.leaseId);
    await refresh(true);
  } catch (err) {
    error.value = formatErr(err);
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
        <UiHeading as="h1" size="lg">Приложения и контейнеры</UiHeading>
        <UiHint>
          Процессы, Docker/Podman-контейнеры и Compose-стеки из <code>akbuzat.toml</code>, живые
          логи и динамическое управление без перезапуска демона.
        </UiHint>
      </div>
      <UiInline :gap="2" wrap>
        <UiButton size="sm" appearance="solid" tone="accent" @click="showAddForm = !showAddForm">
          <AppIcon :name="showAddForm ? 'x' : 'plus'" />
          <span>{{ showAddForm ? "Закрыть" : "Добавить" }}</span>
        </UiButton>
        <UiButton
          v-if="autostartCount > 0"
          size="sm"
          :busy="runningBoot || Boolean(autostartStatus?.running)"
          @click="handleRunAutostart"
        >
          <AppIcon name="play" />
          <span>{{ autostartStatus?.running ? "Автозагрузка…" : "Поднять автозагрузку" }}</span>
        </UiButton>
        <UiButton size="sm" :busy="reloading" @click="handleReload">
          <AppIcon name="refresh-cw" />
          <span>Перезагрузить конфиг</span>
        </UiButton>
        <UiButton size="sm" appearance="quiet" :busy="refreshing" @click="refresh()">
          <AppIcon name="refresh-cw" />
          <span>Обновить</span>
        </UiButton>
      </UiInline>
    </UiInline>

    <AddAppForm
      v-if="showAddForm"
      :busy="adding"
      @cancel="showAddForm = false"
      @submit="handleAdd"
    />

    <div v-if="!loading && apps.length" class="stats-grid">
      <div class="stat-tile">
        <span class="stat-label">Всего приложений</span>
        <span class="stat-value">{{ apps.length }}</span>
      </div>
      <div class="stat-tile">
        <span class="stat-label">Запущено</span>
        <span class="stat-value" :class="{ active: runningCount > 0 }">
          {{ runningCount }} / {{ apps.length }}
        </span>
      </div>
      <div class="stat-tile">
        <span class="stat-label">Автозагрузка</span>
        <span class="stat-value" :class="{ accent: autostartCount > 0 }">
          {{ autostartCount }}
          <span v-if="autostartStatus?.running" class="stat-sub">· запуск…</span>
          <span v-else-if="autostartStatus?.disabledByEnv" class="stat-sub">· выкл. (env)</span>
        </span>
      </div>
      <div class="stat-tile">
        <span class="stat-label">Активных удержаний</span>
        <span class="stat-value" :class="{ accent: totalLeases > 0 }">{{ totalLeases }}</span>
      </div>
    </div>

    <UiMessage v-if="autostartFailed.length" tone="warning">
      Автозагрузка не смогла поднять:
      {{ autostartFailed.map((a) => `${a.id} (${a.phase})`).join(", ") }}.
    </UiMessage>
    <UiMessage v-if="notice" tone="info">{{ notice }}</UiMessage>
    <UiMessage v-if="error" tone="danger">{{ error }}</UiMessage>
    <UiMessage v-if="permissionsError" tone="warning">{{ permissionsError }}</UiMessage>
    <UiCard v-for="row in removed" :key="row.id" tone="warning">
      <UiInline justify="between" wrap>
        <span
          >Приложение «{{ row.id }}» удалено. Сохранены права {{ row.approved.join(", ") }}.</span
        >
        <UiButton size="sm" tone="danger" @click="revokeRemoved(row)">Отозвать все</UiButton>
      </UiInline>
    </UiCard>
    <UiSpinner v-if="loading" label="Загрузка приложений…" />

    <UiCard v-else-if="!apps.length">
      <UiHint>
        В конфигурации <code>akbuzat.toml</code> нет зарегистрированных приложений. Нажмите
        «Добавить» выше или добавьте секцию <code>[[apps]]</code>.
      </UiHint>
    </UiCard>

    <div v-else class="apps-grid">
      <AppCard
        v-for="app in apps"
        :key="app.id"
        :app="app"
        :metrics="metricsById[app.id]"
        :permissions="permissions.find((row) => row.id === app.id)"
        :targets="apps.map((a) => a.id)"
        @permissions-refresh="refresh()"
        :busy-id="busyId"
        @start="handleStart"
        @stop="handleStop"
        @remove="handleRemove"
        @toggle-autostart="handleToggleAutostart"
        @hold="handleHold"
        @renew="handleRenew"
        @release="handleRelease"
      />
    </div>
  </section>
</template>

<style scoped>
.panel-stack {
  display: grid;
  gap: var(--sp-4);
  min-width: 0;
}
.stats-grid {
  display: grid;
  grid-template-columns: repeat(4, minmax(0, 1fr));
  gap: var(--sp-3);
}
.stat-sub {
  font-size: var(--fs-xs);
  font-weight: 400;
  color: var(--muted);
}
.stat-tile {
  display: grid;
  gap: 4px;
  padding: var(--sp-3) var(--sp-4);
  border: 1px solid var(--line);
  border-radius: var(--r-lg);
  background: var(--bg-2);
}
.stat-label {
  color: var(--muted);
  font-size: var(--fs-2xs);
  letter-spacing: var(--track-label);
  text-transform: uppercase;
}
.stat-value {
  font-family: var(--mono);
  font-size: var(--fs-lg);
  font-weight: 600;
  color: var(--text);
}
.stat-value.active {
  color: var(--run);
}
.stat-value.accent {
  color: var(--accent);
}
.apps-grid {
  display: grid;
  gap: var(--sp-3);
  min-width: 0;
}
@media (max-width: 680px) {
  .stats-grid {
    grid-template-columns: 1fr;
  }
}
</style>
