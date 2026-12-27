<script setup lang="ts">
import { ref, watch } from "vue";
import {
  AkbuzatRpcError,
  PROXY_BOOT_PATH,
  buildAppSubdomainOrigin,
  describeRpcError,
  encodeProxyBootstrapHash,
  type AppStatus,
  type PeerInvitation,
} from "@akbuzat/core/modules/protocol/index.ts";
import { callRemoteRpc, createEphemeralProxySession } from "../remote-transport/index.ts";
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

const props = defineProps<{
  profileId: string;
  peer: PeerInvitation;
  privateKey: Uint8Array;
}>();

const apps = ref<AppStatus[]>([]);
const loading = ref(false);
const busyId = ref<string | null>(null);
const error = ref("");

function formatErr(err: unknown): string {
  if (err instanceof AkbuzatRpcError) return describeRpcError(err.code, err.message);
  return err instanceof Error ? err.message : String(err);
}

async function refresh() {
  loading.value = true;
  error.value = "";
  try {
    const ids = await callRemoteRpc<string[]>(props.peer, props.privateKey, "apps.list");
    apps.value = await Promise.all(
      ids.map((id) => callRemoteRpc<AppStatus>(props.peer, props.privateKey, "apps.get", { id })),
    );
  } catch (err) {
    error.value = formatErr(err);
  } finally {
    loading.value = false;
  }
}

async function runAction(id: string, action: "apps.start" | "apps.stop") {
  busyId.value = `${action}:${id}`;
  error.value = "";
  try {
    const updated = await callRemoteRpc<AppStatus>(props.peer, props.privateKey, action, { id });
    apps.value = apps.value.map((item) => (item.id === id ? updated : item));
  } catch (err) {
    error.value = formatErr(err);
  } finally {
    busyId.value = null;
  }
}

async function openProxiedApp(id: string) {
  busyId.value = `open:${id}`;
  error.value = "";
  let popup: Window | null = null;
  try {
    const subOrigin = buildAppSubdomainOrigin(window.location.origin, id, props.profileId);
    // Open tab synchronously within user gesture to avoid mobile popup blockers.
    popup = window.open("about:blank", "_blank");
    if (popup) popup.opener = null;

    const creds = await createEphemeralProxySession(props.peer, props.privateKey, id);
    const bootHash = encodeProxyBootstrapHash({
      v: 1,
      app: creds.app,
      hub: creds.hub,
      route: creds.route,
      publicHex: creds.publicHex,
      privateKeyHex: creds.privateKeyHex,
      hubOrigin: window.location.origin,
      expiresAtMs: creds.expiresAtMs,
    });
    const url = `${subOrigin}${PROXY_BOOT_PATH}${bootHash}`;
    if (popup && !popup.closed) {
      popup.location.replace(url);
    } else {
      window.open(url, "_blank", "noopener");
    }
  } catch (err) {
    popup?.close();
    error.value = formatErr(err);
  } finally {
    busyId.value = null;
  }
}

watch(
  () => props.peer.route,
  () => void refresh(),
  { immediate: true },
);
</script>

<template>
  <UiCard>
    <UiInline justify="between" wrap>
      <UiHeading as="h2" size="sm">Доступные приложения</UiHeading>
      <UiButton size="sm" :busy="loading" @click="refresh">
        <AppIcon name="refresh-cw" />
        <span>Обновить</span>
      </UiButton>
    </UiInline>

    <UiMessage v-if="error" tone="danger">{{ error }}</UiMessage>
    <UiSpinner v-if="loading && !apps.length" label="Запрос через Noise KK…" />
    <UiHint v-else-if="!apps.length">
      Нет приложений с правом apps.get.* или apps.proxy.*.
    </UiHint>

    <div v-else class="apps-list">
      <div v-for="app in apps" :key="app.id" class="app-row">
        <UiInline :gap="2">
          <UiStatusDot :tone="app.running ? 'success' : 'muted'" />
          <span class="app-id">{{ app.id }}</span>
          <UiBadge :tone="app.running ? 'success' : 'neutral'">
            {{ app.running ? "Запущено" : "Остановлено" }}
          </UiBadge>
        </UiInline>
        <UiInline :gap="2">
          <UiButton
            v-if="app.proxyable"
            size="sm"
            appearance="solid"
            tone="accent"
            :busy="busyId === `open:${app.id}`"
            @click="openProxiedApp(app.id)"
          >
            <AppIcon name="external-link" />
            <span>Открыть</span>
          </UiButton>
          <UiButton
            size="sm"
            :appearance="app.proxyable ? 'outline' : 'solid'"
            :tone="app.proxyable ? 'neutral' : 'accent'"
            :busy="busyId === `apps.start:${app.id}`"
            @click="runAction(app.id, 'apps.start')"
          >
            <AppIcon name="play" />
            <span>Старт</span>
          </UiButton>
          <UiButton
            size="sm"
            tone="danger"
            :busy="busyId === `apps.stop:${app.id}`"
            @click="runAction(app.id, 'apps.stop')"
          >
            <AppIcon name="square" />
            <span>Стоп</span>
          </UiButton>
        </UiInline>
      </div>
    </div>
  </UiCard>
</template>

<style scoped>
.apps-list {
  display: grid;
  gap: var(--sp-2);
}
.app-row {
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
.app-id {
  font-family: var(--mono);
  font-weight: 500;
  color: var(--text);
}
</style>
