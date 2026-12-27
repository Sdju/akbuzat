<script setup lang="ts">
import { onMounted, reactive, ref } from "vue";
import {
  AkbuzatRpcError,
  describeRpcError,
  type HubConfigInfo,
  type PairedClientSummary,
  type PeerInvitation,
} from "@akbuzat/core/modules/protocol/index.ts";
import { copyToClipboard, shortKey } from "../../common/format.ts";
import {
  callOperatorRpc,
  fetchClientQr,
  fetchHubConfig,
  listPairedClients,
  listServices,
  revokeClient,
} from "../operator-api/index.ts";
import { UiBadge } from "../ui/UiBadge/index.ts";
import { UiButton } from "../ui/UiButton/index.ts";
import { UiCard } from "../ui/UiCard/index.ts";
import { UiHeading } from "../ui/UiHeading/index.ts";
import { UiHint } from "../ui/UiHint/index.ts";
import { UiInline } from "../ui/UiInline/index.ts";
import { UiMessage } from "../ui/UiMessage/index.ts";
import { UiSpinner } from "../ui/UiSpinner/index.ts";
import { UiStatusDot } from "../ui/UiStatusDot/index.ts";
import { AppIcon } from "../ui/icons/index.ts";
import { statusLabel, statusTone, summarizeAccess } from "./helpers.ts";
import PairClientForm from "./PairClientForm.vue";

const clients = ref<PairedClientSummary[]>([]);
const knownApps = ref<string[]>([]);
const knownServices = ref<string[]>([]);
const hubConfig = ref<HubConfigInfo>({ url: null, hasToken: false });
const loading = ref(true);
const error = ref("");
const info = ref("");
const busyId = ref<string | null>(null);
const confirmRevokeId = ref<string | null>(null);
const showPairForm = ref(false);
const qrMap = reactive<Record<string, string>>({});
const inviteMap = reactive<Record<string, string>>({});
const detailsOpen = reactive<Record<string, boolean>>({});
const copiedId = ref<string | null>(null);

function formatErr(err: unknown): string {
  if (err instanceof AkbuzatRpcError) return describeRpcError(err.code, err.message);
  return err instanceof Error ? err.message : String(err);
}

async function refresh() {
  loading.value = true;
  error.value = "";
  try {
    const [clientList, apps, services, hub] = await Promise.all([
      listPairedClients(),
      callOperatorRpc<string[]>("apps.list").catch(() => []),
      listServices().catch(() => []),
      fetchHubConfig().catch(() => ({ url: null, hasToken: false })),
    ]);
    clients.value = clientList;
    knownApps.value = apps;
    knownServices.value = services;
    hubConfig.value = hub;
  } catch (err) {
    error.value = formatErr(err);
  } finally {
    loading.value = false;
  }
}

async function handlePaired(result: {
  id: string;
  invitation: PeerInvitation;
  qrDataUrl: string | null;
}) {
  showPairForm.value = false;
  info.value = `Устройство «${result.id}» добавлено. Отсканируйте QR-код в Hub-клиенте.`;
  inviteMap[result.id] = JSON.stringify(result.invitation);
  if (result.qrDataUrl) {
    qrMap[result.id] = result.qrDataUrl;
  }
  await refresh();
}

async function copyInvite(id: string) {
  const json = inviteMap[id];
  if (!json) return;
  if (await copyToClipboard(json)) {
    copiedId.value = id;
    setTimeout(() => {
      if (copiedId.value === id) copiedId.value = null;
    }, 1500);
  }
}

async function toggleQr(id: string) {
  if (qrMap[id]) {
    delete qrMap[id];
    return;
  }
  busyId.value = `qr:${id}`;
  error.value = "";
  try {
    const { dataUrl } = await fetchClientQr(id);
    qrMap[id] = dataUrl;
  } catch (err) {
    error.value = formatErr(err);
  } finally {
    busyId.value = null;
  }
}

async function handleRevoke(id: string) {
  busyId.value = `revoke:${id}`;
  error.value = "";
  try {
    await revokeClient(id);
    delete qrMap[id];
    delete inviteMap[id];
    delete detailsOpen[id];
    confirmRevokeId.value = null;
    info.value = "";
    await refresh();
  } catch (err) {
    error.value = formatErr(err);
  } finally {
    busyId.value = null;
  }
}

onMounted(() => void refresh());
</script>

<template>
  <section class="panel-stack">
    <UiInline justify="between" wrap>
      <div>
        <UiHeading as="h1" size="lg">Удалённый доступ</UiHeading>
        <UiHint>
          Управляйте приложениями с телефона или другого ПК через зашифрованное соединение.
        </UiHint>
      </div>
      <UiInline :gap="2" wrap>
        <UiButton
          size="sm"
          :appearance="showPairForm ? 'outline' : 'solid'"
          :tone="showPairForm ? 'neutral' : 'accent'"
          @click="showPairForm = !showPairForm"
        >
          <AppIcon :name="showPairForm ? 'x' : 'plus'" />
          <span>{{ showPairForm ? "Закрыть" : "Подключить устройство" }}</span>
        </UiButton>
        <UiButton size="sm" :busy="loading" @click="refresh">
          <AppIcon name="refresh-cw" />
          <span>Обновить</span>
        </UiButton>
      </UiInline>
    </UiInline>

    <PairClientForm
      v-if="showPairForm"
      :known-apps="knownApps"
      :known-services="knownServices"
      :default-hub-url="hubConfig.url"
      @paired="handlePaired"
    />

    <UiMessage v-if="error" tone="danger">{{ error }}</UiMessage>
    <UiMessage v-if="info" tone="success">{{ info }}</UiMessage>
    <UiSpinner v-if="loading && !clients.length" label="Загрузка списка устройств…" />

    <UiCard v-else-if="!clients.length && !showPairForm" class="empty-card">
      <div class="empty-head">
        <AppIcon name="smartphone" />
        <UiHeading as="h2" size="md">Подключённых устройств пока нет</UiHeading>
        <UiHint>
          Привяжите телефон или второй компьютер за 3 шага, чтобы запускать приложения и следить за
          событиями удалённо.
        </UiHint>
      </div>

      <div class="steps-grid">
        <div class="step-item">
          <span class="step-num">1</span>
          <span class="step-title">Откройте клиент</span>
          <UiHint>Откройте Hub-клиент на устройстве и скопируйте его ключ.</UiHint>
        </div>
        <div class="step-item">
          <span class="step-num">2</span>
          <span class="step-title">Выдайте доступ</span>
          <UiHint>Вставьте ключ здесь, задайте имя устройства и выберите уровень прав.</UiHint>
        </div>
        <div class="step-item">
          <span class="step-num">3</span>
          <span class="step-title">Отсканируйте QR</span>
          <UiHint>Наведите камеру в Hub-клиенте на готовый QR-код.</UiHint>
        </div>
      </div>

      <UiInline :gap="2" wrap>
        <UiButton appearance="solid" tone="accent" @click="showPairForm = true">
          <AppIcon name="plus" />
          <span>Подключить устройство</span>
        </UiButton>
        <UiButton appearance="quiet" href="/remote.html">
          <AppIcon name="external-link" />
          <span>Открыть Hub-клиент</span>
        </UiButton>
      </UiInline>
    </UiCard>

    <div v-else-if="clients.length" class="client-list">
      <UiCard v-for="client in clients" :key="client.id">
        <div class="client-row">
          <div class="client-info">
            <UiInline :gap="2" wrap>
              <AppIcon name="smartphone" />
              <UiHeading as="h2" size="md">{{ client.id }}</UiHeading>
              <UiBadge
                :tone="
                  statusTone(client.status) === 'danger'
                    ? 'danger'
                    : statusTone(client.status) === 'success'
                      ? 'success'
                      : 'neutral'
                "
              >
                <UiStatusDot :tone="statusTone(client.status)" />
                <span>{{ statusLabel(client.status) }}</span>
              </UiBadge>
            </UiInline>
            <UiMessage v-if="client.status?.lastError" tone="danger">
              Hub: {{ client.status.lastError }}
            </UiMessage>
            <div class="client-summary">
              <span>{{ summarizeAccess(client.permissions) }}</span>
              <span class="sep">·</span>
              <button
                type="button"
                class="details-toggle"
                @click="detailsOpen[client.id] = !detailsOpen[client.id]"
              >
                <span>{{ detailsOpen[client.id] ? "Скрыть детали" : "Подробнее" }}</span>
                <AppIcon :name="detailsOpen[client.id] ? 'chevron-up' : 'chevron-down'" />
              </button>
            </div>
          </div>

          <UiInline :gap="2" wrap>
            <UiButton size="sm" :busy="busyId === `qr:${client.id}`" @click="toggleQr(client.id)">
              <AppIcon name="qr-code" />
              <span>{{ qrMap[client.id] ? "Скрыть QR" : "QR-код" }}</span>
            </UiButton>

            <template v-if="confirmRevokeId === client.id">
              <UiButton
                size="sm"
                appearance="solid"
                tone="danger"
                :busy="busyId === `revoke:${client.id}`"
                @click="handleRevoke(client.id)"
              >
                Подтвердить
              </UiButton>
              <UiButton size="sm" appearance="quiet" @click="confirmRevokeId = null">
                Отмена
              </UiButton>
            </template>
            <UiButton v-else size="sm" appearance="quiet" tone="danger" @click="confirmRevokeId = client.id">
              <AppIcon name="trash-2" />
              <span>Отозвать</span>
            </UiButton>
          </UiInline>
        </div>

        <div v-if="detailsOpen[client.id]" class="details-drawer">
          <div class="meta-line">
            <span class="meta-key">Hub:</span>
            <code>{{ client.hub }}</code>
            <template v-if="client.publicHex">
              <span class="sep">·</span>
              <span class="meta-key">Ключ:</span>
              <code :title="client.publicHex">{{ shortKey(client.publicHex, 8, 6) }}</code>
            </template>
          </div>
          <UiInline :gap="1" wrap>
            <UiBadge v-for="perm in client.permissions" :key="perm" mono>
              {{ perm }}
            </UiBadge>
            <UiHint v-if="!client.permissions.length" as="span">Права не выданы.</UiHint>
          </UiInline>
        </div>

        <div v-if="qrMap[client.id]" class="qr-drawer">
          <img :src="qrMap[client.id]" :alt="`QR для ${client.id}`" class="qr-image" />
          <div class="qr-actions">
            <UiHint>Отсканируйте этот QR-код в Hub-клиенте на устройстве.</UiHint>
            <UiInline :gap="2" wrap>
              <a :href="qrMap[client.id]" :download="`${client.id}-qr.png`" class="download-btn">
                <AppIcon name="download" />
                <span>Скачать PNG</span>
              </a>
              <UiButton
                v-if="inviteMap[client.id]"
                size="sm"
                appearance="quiet"
                @click="copyInvite(client.id)"
              >
                <AppIcon :name="copiedId === client.id ? 'check' : 'copy'" />
                <span>{{ copiedId === client.id ? "Скопировано" : "Скопировать JSON" }}</span>
              </UiButton>
            </UiInline>
          </div>
        </div>
      </UiCard>
    </div>
  </section>
</template>

<style scoped>
.panel-stack {
  display: grid;
  gap: var(--sp-4);
  min-width: 0;
}
.empty-card {
  gap: var(--sp-4);
}
.empty-head {
  display: grid;
  gap: 6px;
}
.steps-grid {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: var(--sp-3);
}
.step-item {
  display: grid;
  gap: 6px;
  align-content: start;
  padding: var(--sp-3);
  border: 1px solid var(--line);
  border-radius: var(--r-md);
  background: var(--bg-sunken);
}
.step-num {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 22px;
  height: 22px;
  border-radius: var(--r-full);
  border: 1px solid var(--accent);
  color: var(--accent);
  font-family: var(--mono);
  font-size: var(--fs-2xs);
  font-weight: 600;
}
.step-title {
  font-size: var(--fs-sm);
  font-weight: 500;
  color: var(--text);
}
.client-list {
  display: grid;
  gap: var(--sp-3);
  min-width: 0;
}
.client-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--sp-3);
  flex-wrap: wrap;
}
.client-info {
  display: grid;
  gap: 4px;
  min-width: 0;
}
.client-summary {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: var(--fs-xs);
  color: var(--muted);
  flex-wrap: wrap;
}
.sep {
  color: var(--faint);
}
.details-toggle {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  color: var(--muted);
  font-size: var(--fs-xs);
}
.details-toggle:hover {
  color: var(--text);
}
.details-drawer {
  display: grid;
  gap: var(--sp-2);
  padding-top: var(--sp-3);
  border-top: 1px solid var(--line);
}
.meta-line {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: var(--fs-xs);
  color: var(--muted);
  flex-wrap: wrap;
}
.meta-key {
  color: var(--faint);
}
.qr-drawer {
  display: flex;
  align-items: center;
  gap: var(--sp-4);
  flex-wrap: wrap;
  padding-top: var(--sp-3);
  border-top: 1px solid var(--line);
}
.qr-actions {
  display: grid;
  gap: var(--sp-2);
  flex: 1;
  min-width: 220px;
}
.qr-image {
  width: 184px;
  height: 184px;
  image-rendering: pixelated;
  border-radius: var(--r-sm);
  background: #ffffff;
  padding: 6px;
}
.download-btn {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  min-height: var(--control-h-sm);
  padding: 0 10px;
  border: 1px solid var(--line);
  border-radius: var(--r-sm);
  font-size: var(--fs-xs);
  color: var(--text);
  transition:
    border-color var(--t-fast),
    background var(--t-fast);
}
.download-btn:hover {
  border-color: var(--line-strong);
  background: var(--hover);
}
@media (max-width: 760px) {
  .steps-grid {
    grid-template-columns: 1fr;
  }
}
</style>
