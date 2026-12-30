<script setup lang="ts">
import { computed, ref } from "vue";
import type { AppMetrics, AppStatus } from "@akbuzat/core/modules/protocol/index.ts";
import { copyToClipboard, formatRemainingMs } from "../../common/format.ts";
import { UiBadge } from "../ui/UiBadge/index.ts";
import { UiButton } from "../ui/UiButton/index.ts";
import { UiCard } from "../ui/UiCard/index.ts";
import { UiControl } from "../ui/UiControl/index.ts";
import { UiField } from "../ui/UiField/index.ts";
import { UiHeading } from "../ui/UiHeading/index.ts";
import { UiHint } from "../ui/UiHint/index.ts";
import { UiInline } from "../ui/UiInline/index.ts";
import { UiStatusDot } from "../ui/UiStatusDot/index.ts";
import { AppIcon } from "../ui/icons/index.ts";
import type { AppPermissions } from "../operator-api/index.ts";
import PermissionsEditor from "./PermissionsEditor.vue";
import AppLogsDrawer from "./AppLogsDrawer.vue";
import AppMetricsRow from "./AppMetricsRow.vue";

const TTL_PRESETS = [
  { label: "1 мин", sec: "60" },
  { label: "5 мин", sec: "300" },
  { label: "15 мин", sec: "900" },
  { label: "1 час", sec: "3600" },
];

const props = defineProps<{
  app: AppStatus;
  metrics?: AppMetrics;
  permissions?: AppPermissions;
  targets: string[];
  busyId: string | null;
}>();

const emit = defineEmits<{
  "permissions-refresh": [];
  start: [id: string];
  stop: [id: string];
  remove: [id: string];
  "toggle-autostart": [payload: { id: string; enabled: boolean }];
  hold: [payload: { appId: string; reason: string; ttl: number }];
  renew: [payload: { appId: string; leaseId: string }];
  release: [payload: { appId: string; leaseId: string }];
}>();

const showHoldForm = ref(false);
const showPermissions = ref(false);
const pending = computed(() => {
  const declared =
    props.permissions?.requested.filter((p) => !props.permissions?.effective.includes(p)).length ??
    0;
  const dynamic = props.permissions?.pendingRequests?.length ?? 0;
  return declared + dynamic;
});
const showLogs = ref(false);
const holdReason = ref("Операторское удержание");
const holdTtl = ref("300");
const copiedUrl = ref(false);

const primaryUrl = computed<string | null>(() => {
  if (props.app.transport === "none") return null;
  if (props.app.url !== undefined) return props.app.url;
  return `https://${props.app.id}.ak.localhost:8443/`;
});

const extraDomains = computed<string[]>(() => {
  const list = props.app.domains ?? [];
  if (!primaryUrl.value) return list;
  try {
    const primaryHost = new URL(primaryUrl.value).hostname.toLowerCase();
    return list.filter((d) => d.toLowerCase() !== primaryHost);
  } catch {
    return list;
  }
});

const isStatic = computed(() => props.app.runtime === "static");

const runtimeLabel = computed(() => {
  const rt = props.app.runtime ?? "process";
  if (rt === "static") return props.app.spa ? "static · SPA" : "static";
  return props.app.image ? `${rt}: ${props.app.image}` : rt;
});

function leaseProgress(remainingMs: number, ttlSec: number): number {
  if (ttlSec <= 0) return 0;
  return Math.max(0, Math.min(100, Math.round((remainingMs / (ttlSec * 1000)) * 100)));
}

async function copyAppUrl() {
  if (!primaryUrl.value) return;
  if (await copyToClipboard(primaryUrl.value)) {
    copiedUrl.value = true;
    setTimeout(() => {
      copiedUrl.value = false;
    }, 1500);
  }
}

function submitHold() {
  const ttl = Math.min(3600, Math.max(1, Number(holdTtl.value) || 60));
  emit("hold", {
    appId: props.app.id,
    reason: holdReason.value.trim() || "Hold",
    ttl,
  });
  showHoldForm.value = false;
}

function confirmRemove() {
  if (window.confirm(`Удалить приложение «${props.app.id}» из конфигурации и остановить его?`)) {
    emit("remove", props.app.id);
  }
}
</script>

<template>
  <UiCard>
    <div class="app-header">
      <div class="app-identity">
        <UiInline :gap="2" wrap>
          <UiStatusDot :tone="app.running ? 'success' : 'muted'" :size="9" />
          <UiHeading as="h2" size="md">{{ app.id }}</UiHeading>
          <UiBadge :tone="app.running ? 'success' : 'neutral'">
            {{ isStatic ? "Активно" : app.running ? "Запущено" : "Остановлено" }}
          </UiBadge>
          <UiBadge tone="neutral">{{ runtimeLabel }}</UiBadge>
          <UiBadge v-if="app.transport === 'none'" tone="neutral">фоновый</UiBadge>
          <UiBadge v-if="app.autostart" tone="accent">автозагрузка</UiBadge>
          <UiBadge v-if="app.restart && app.restart !== 'no'" tone="neutral">
            restart: {{ app.restart }}
          </UiBadge>
          <UiBadge v-if="app.restartPending" tone="info">перезапуск…</UiBadge>
          <UiBadge v-if="app.restartExhausted" tone="danger">лимит рестартов</UiBadge>
        </UiInline>
        <div v-if="primaryUrl" class="app-url-row">
          <a
            :href="primaryUrl"
            target="_blank"
            rel="noopener noreferrer"
            class="app-url"
            title="Открыть приложение в новой вкладке"
          >
            {{ primaryUrl }}
          </a>
          <button
            type="button"
            class="icon-mini"
            :title="copiedUrl ? 'Адрес скопирован' : 'Скопировать адрес'"
            @click="copyAppUrl"
          >
            <AppIcon :name="copiedUrl ? 'check' : 'copy'" />
          </button>
        </div>
        <div v-if="extraDomains.length || app.dependsOn?.length" class="app-domains-row">
          <UiBadge v-for="pattern in extraDomains" :key="pattern" tone="neutral">
            {{ pattern }}
          </UiBadge>
          <UiBadge v-for="dep in app.dependsOn ?? []" :key="`dep:${dep}`" tone="neutral">
            depends_on: {{ dep }}
          </UiBadge>
        </div>
        <AppMetricsRow v-if="!isStatic && app.running && metrics?.available" :metrics="metrics" />
        <UiHint v-if="isStatic && app.staticRoot">
          Каталог: <code>{{ app.staticRoot }}</code>
          <span v-if="app.staticIndex && app.staticIndex !== 'index.html'">
            · index: <code>{{ app.staticIndex }}</code>
          </span>
          <span v-if="app.staticBrowse"> · browse</span>
        </UiHint>
        <UiHint v-if="app.lastError && !app.running">
          Последняя ошибка: {{ app.lastError }}
          <span v-if="app.restarts"> · рестартов: {{ app.restarts }}</span>
        </UiHint>
      </div>

      <UiInline :gap="2" wrap>
        <UiButton
          v-if="!isStatic"
          size="sm"
          appearance="quiet"
          :active="Boolean(app.autostart)"
          :busy="busyId === `autostart:${app.id}`"
          :title="app.autostart ? 'Убрать из автозагрузки' : 'Добавить в автозагрузку Akbuzat'"
          @click="emit('toggle-autostart', { id: app.id, enabled: !app.autostart })"
        >
          <AppIcon :name="app.autostart ? 'check' : 'clock'" />
          <span>{{ app.autostart ? "Автозагрузка" : "В автозагрузку" }}</span>
        </UiButton>
        <UiButton
          v-if="primaryUrl"
          size="sm"
          appearance="quiet"
          :href="primaryUrl"
          title="Открыть через Caddy"
        >
          <AppIcon name="external-link" />
          <span>Открыть</span>
        </UiButton>
        <UiButton
          v-if="permissions && !isStatic"
          size="sm"
          appearance="quiet"
          :active="showPermissions"
          :aria-expanded="showPermissions"
          @click="showPermissions = !showPermissions"
        >
          <AppIcon name="shield" /> Разрешения
          <UiBadge v-if="pending" tone="accent">{{ pending }} на проверку</UiBadge>
        </UiButton>
        <UiButton v-if="!isStatic" size="sm" appearance="quiet" @click="showLogs = !showLogs">
          <AppIcon name="terminal" />
          <span>{{ showLogs ? "Скрыть логи" : "Логи" }}</span>
        </UiButton>
        <UiButton
          v-if="!isStatic && !app.running"
          size="sm"
          appearance="solid"
          tone="accent"
          :busy="busyId === app.id"
          @click="emit('start', app.id)"
        >
          <AppIcon name="play" />
          <span>Запустить</span>
        </UiButton>
        <UiButton
          v-else-if="!isStatic"
          size="sm"
          tone="danger"
          :busy="busyId === app.id"
          @click="
            showHoldForm = false;
            emit('stop', app.id);
          "
        >
          <AppIcon name="square" />
          <span>Остановить</span>
        </UiButton>
        <UiButton
          size="sm"
          appearance="quiet"
          tone="danger"
          :busy="busyId === `remove:${app.id}`"
          title="Удалить приложение"
          @click="confirmRemove"
        >
          <AppIcon name="trash-2" />
        </UiButton>
      </UiInline>
    </div>

    <PermissionsEditor
      v-if="showPermissions && permissions"
      :key="permissions.revision"
      :row="permissions"
      :targets="targets"
      @refresh="emit('permissions-refresh')"
    />
    <AppLogsDrawer v-if="!isStatic && showLogs" :app-id="app.id" />

    <div v-if="!isStatic" class="leases-section">
      <UiInline justify="between" wrap>
        <span class="section-label">Удержания ({{ app.leases?.length ?? 0 }})</span>
        <UiButton
          v-if="app.running"
          size="sm"
          appearance="quiet"
          @click="showHoldForm = !showHoldForm"
        >
          <AppIcon :name="showHoldForm ? 'chevron-up' : 'plus'" />
          <span>{{ showHoldForm ? "Скрыть форму" : "Добавить удержание" }}</span>
        </UiButton>
      </UiInline>

      <div v-if="app.leases?.length" class="lease-list">
        <div v-for="lease in app.leases" :key="lease.id" class="lease-row">
          <div class="lease-meta">
            <span class="lease-reason">{{ lease.reason }}</span>
            <div class="lease-sub-row">
              <span class="lease-sub">
                TTL {{ lease.ttl }}с · осталось {{ formatRemainingMs(lease.remainingMs) }}
              </span>
              <div class="lease-bar" aria-hidden="true">
                <div
                  class="lease-bar-fill"
                  :style="{ width: `${leaseProgress(lease.remainingMs, lease.ttl)}%` }"
                />
              </div>
            </div>
          </div>
          <UiInline :gap="1">
            <UiButton
              size="sm"
              appearance="quiet"
              :busy="busyId === `renew:${lease.id}`"
              @click="emit('renew', { appId: app.id, leaseId: lease.id })"
            >
              Продлить
            </UiButton>
            <UiButton
              size="sm"
              appearance="quiet"
              tone="danger"
              :busy="busyId === `release:${lease.id}`"
              @click="emit('release', { appId: app.id, leaseId: lease.id })"
            >
              Снять
            </UiButton>
          </UiInline>
        </div>
      </div>
      <UiHint v-else>
        {{
          app.running
            ? "Активных удержаний нет — процесс остановится по правилам lifetime."
            : "Запустите приложение, чтобы создать удержание."
        }}
      </UiHint>

      <form v-if="app.running && showHoldForm" class="hold-box" @submit.prevent="submitHold">
        <div class="hold-form">
          <UiField v-slot="{ control }" label="Причина удержания">
            <UiControl
              v-bind="control"
              v-model="holdReason"
              placeholder="Например: Сборка проекта"
            />
          </UiField>
          <UiField v-slot="{ control }" label="TTL (1–3600 с)">
            <UiControl v-bind="control" v-model="holdTtl" type="number" min="1" max="3600" mono />
          </UiField>
          <div class="hold-submit">
            <UiButton
              type="submit"
              size="sm"
              appearance="solid"
              tone="accent"
              :busy="busyId === `hold:${app.id}`"
            >
              <AppIcon name="lock" />
              <span>Удержать</span>
            </UiButton>
          </div>
        </div>
        <UiInline :gap="1" wrap>
          <span class="preset-label">Быстро:</span>
          <UiButton
            v-for="preset in TTL_PRESETS"
            :key="preset.sec"
            size="sm"
            shape="pill"
            :active="holdTtl === preset.sec"
            @click="holdTtl = preset.sec"
          >
            {{ preset.label }}
          </UiButton>
        </UiInline>
      </form>
    </div>
  </UiCard>
</template>

<style scoped>
.app-header {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: var(--sp-3);
  flex-wrap: wrap;
}
.app-identity {
  display: grid;
  gap: 4px;
  min-width: 0;
}
.app-url-row {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
}
.app-domains-row {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
  margin-top: 2px;
}
.app-url {
  font-family: var(--mono);
  font-size: var(--fs-xs);
  color: var(--muted);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.app-url:hover {
  color: var(--accent);
}
.icon-mini {
  display: inline-flex;
  align-items: center;
  padding: 2px;
  border-radius: var(--r-sm);
  color: var(--faint);
}
.icon-mini:hover {
  color: var(--text);
  background: var(--hover);
}
.leases-section {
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
.lease-list {
  display: grid;
  gap: var(--sp-2);
}
.lease-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--sp-3);
  padding: var(--sp-2) var(--sp-3);
  border: 1px solid var(--line);
  border-radius: var(--r-md);
  background: var(--bg-sunken);
  flex-wrap: wrap;
}
.lease-meta {
  display: grid;
  gap: 4px;
  min-width: 0;
  flex: 1;
}
.lease-reason {
  color: var(--text);
  font-size: var(--fs-xs);
  font-weight: 500;
}
.lease-sub-row {
  display: flex;
  align-items: center;
  gap: var(--sp-2);
  flex-wrap: wrap;
}
.lease-sub {
  color: var(--muted);
  font-size: var(--fs-2xs);
  font-family: var(--mono);
}
.lease-bar {
  width: 88px;
  height: 4px;
  border-radius: var(--r-full);
  background: var(--bg-4);
  overflow: hidden;
}
.lease-bar-fill {
  height: 100%;
  background: var(--accent);
  transition: width var(--t-base);
}
.hold-box {
  display: grid;
  gap: var(--sp-2);
  padding: var(--sp-3);
  border: 1px solid var(--line);
  border-radius: var(--r-md);
  background: var(--bg-sunken);
}
.hold-form {
  display: grid;
  grid-template-columns: minmax(0, 1fr) 132px auto;
  gap: var(--sp-2);
  align-items: end;
}
.hold-submit {
  display: flex;
}
.preset-label {
  font-size: var(--fs-2xs);
  color: var(--faint);
}
@media (max-width: 680px) {
  .hold-form {
    grid-template-columns: 1fr;
  }
}
</style>
