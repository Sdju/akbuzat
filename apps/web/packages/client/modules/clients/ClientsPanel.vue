<script setup lang="ts">
import { onMounted, reactive, ref } from "vue";
import type { PairedClientSummary } from "@akbuzat/core/modules/protocol/index.ts";
import { shortKey } from "../../common/format.ts";
import {
  callOperatorRpc,
  fetchClientQr,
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
import { AppIcon } from "../ui/icons/index.ts";
import PairClientForm from "./PairClientForm.vue";

const clients = ref<PairedClientSummary[]>([]);
const knownApps = ref<string[]>([]);
const knownServices = ref<string[]>([]);
const loading = ref(true);
const error = ref("");
const busyId = ref<string | null>(null);
const qrMap = reactive<Record<string, string>>({});

async function refresh() {
  loading.value = true;
  error.value = "";
  try {
    const [clientList, apps, services] = await Promise.all([
      listPairedClients(),
      callOperatorRpc<string[]>("apps.list").catch(() => []),
      listServices().catch(() => []),
    ]);
    clients.value = clientList;
    knownApps.value = apps;
    knownServices.value = services;
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err);
  } finally {
    loading.value = false;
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
    error.value = err instanceof Error ? err.message : String(err);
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
    await refresh();
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err);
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
        <UiHeading as="h1" size="lg">Удалённые клиенты и Hub</UiHeading>
        <UiHint>
          Привязка устройств через Noise KK, индивидуальные права и выдача QR-приглашений из
          clients.qr.
        </UiHint>
      </div>
      <UiInline :gap="2">
        <UiButton size="sm" appearance="quiet" href="/remote.html">
          <AppIcon name="smartphone" />
          <span>Открыть удалённый клиент</span>
        </UiButton>
        <UiButton size="sm" @click="refresh">
          <AppIcon name="refresh-cw" />
          <span>Обновить</span>
        </UiButton>
      </UiInline>
    </UiInline>

    <PairClientForm :known-apps="knownApps" :known-services="knownServices" @paired="refresh" />

    <UiMessage v-if="error" tone="danger">{{ error }}</UiMessage>
    <UiSpinner v-if="loading" label="Загрузка списка клиентов…" />

    <UiCard v-else-if="!clients.length">
      <UiHint>Нет привязанных удалённых клиентов в $AKBUZAT_RUNTIME/clients.</UiHint>
    </UiCard>

    <div v-else class="client-list">
      <UiCard v-for="client in clients" :key="client.id">
        <UiInline justify="between" wrap>
          <UiInline :gap="2" wrap>
            <AppIcon name="smartphone" />
            <UiHeading as="h2" size="md">{{ client.id }}</UiHeading>
            <UiBadge mono>{{ client.hub }}</UiBadge>
            <UiBadge v-if="client.publicHex" mono
              >key {{ shortKey(client.publicHex, 8, 6) }}</UiBadge
            >
          </UiInline>

          <UiInline :gap="2">
            <UiButton size="sm" :busy="busyId === `qr:${client.id}`" @click="toggleQr(client.id)">
              <AppIcon name="qr-code" />
              <span>{{ qrMap[client.id] ? "Скрыть QR" : "Показать QR" }}</span>
            </UiButton>
            <UiButton
              size="sm"
              tone="danger"
              :busy="busyId === `revoke:${client.id}`"
              @click="handleRevoke(client.id)"
            >
              <AppIcon name="trash-2" />
              <span>Отозвать</span>
            </UiButton>
          </UiInline>
        </UiInline>

        <UiInline :gap="1" wrap>
          <UiBadge v-for="perm in client.permissions" :key="perm" tone="accent" mono>
            {{ perm }}
          </UiBadge>
          <UiHint v-if="!client.permissions.length" as="span">Права не выданы.</UiHint>
        </UiInline>

        <div v-if="qrMap[client.id]" class="qr-drawer">
          <img :src="qrMap[client.id]" :alt="`QR для ${client.id}`" class="qr-image" />
          <UiHint>
            Отсканируйте этот QR в удалённом клиенте (/remote.html) или сохраните PNG для импорта.
          </UiHint>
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
.client-list {
  display: grid;
  gap: var(--sp-3);
}
.qr-drawer {
  display: flex;
  align-items: center;
  gap: var(--sp-4);
  flex-wrap: wrap;
  padding-top: var(--sp-2);
  border-top: 1px solid var(--line);
}
.qr-image {
  width: 196px;
  height: 196px;
  image-rendering: pixelated;
  border-radius: var(--r-sm);
  background: #ffffff;
  padding: 6px;
}
</style>
