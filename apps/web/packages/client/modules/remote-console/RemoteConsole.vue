<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref, watch } from "vue";
import type { TunnelStatusSnapshot } from "@akbuzat/core/modules/noise/index.ts";
import { PairingCard, useRemotePairing } from "../remote-pairing/index.ts";
import { reconnectTunnel, subscribeTunnelStatus } from "../remote-transport/index.ts";
import { ThemeSwitcher } from "../theme/index.ts";
import { UiBadge } from "../ui/UiBadge/index.ts";
import { UiBrandLogo } from "../ui/UiBrandLogo/index.ts";
import { UiButton } from "../ui/UiButton/index.ts";
import { UiHeading } from "../ui/UiHeading/index.ts";
import { UiHint } from "../ui/UiHint/index.ts";
import { UiInline } from "../ui/UiInline/index.ts";
import { UiStatusDot } from "../ui/UiStatusDot/index.ts";
import { AppIcon } from "../ui/icons/index.ts";
import RemoteAppsSection from "./RemoteAppsSection.vue";
import RemoteEventsSection from "./RemoteEventsSection.vue";
import RemoteServicesSection from "./RemoteServicesSection.vue";

const { activeProfile, privateKeyBytes, profiles, selectRemoteProfile } = useRemotePairing();
const showPairing = ref(!activeProfile.value);
const isStandaloneHub = ref(true);
const tunnelStatus = ref<TunnelStatusSnapshot>({
  state: "idle",
  latencyMs: null,
  lastError: null,
});

let stopStatusWatch: (() => void) | null = null;

function attachTunnelWatch() {
  stopStatusWatch?.();
  stopStatusWatch = null;
  if (!activeProfile.value) return;
  stopStatusWatch = subscribeTunnelStatus(
    activeProfile.value.invitation,
    privateKeyBytes.value,
    (next) => {
      tunnelStatus.value = next;
    },
  );
}

function handleReconnect() {
  if (!activeProfile.value) return;
  reconnectTunnel(activeProfile.value.invitation, privateKeyBytes.value);
}

function handleVisibilityOrOnline() {
  if (typeof document !== "undefined" && document.visibilityState === "hidden") return;
  if (tunnelStatus.value.state === "reconnecting" || tunnelStatus.value.state === "error") {
    handleReconnect();
  }
}

watch([activeProfile, privateKeyBytes], attachTunnelWatch, { immediate: true });

onMounted(async () => {
  if (typeof window !== "undefined") {
    window.addEventListener("online", handleVisibilityOrOnline);
    document.addEventListener("visibilitychange", handleVisibilityOrOnline);
  }

  // Detect whether we are hosted on standalone Hub (no operator UI at `/`).
  try {
    const res = await fetch("/healthz", { cache: "no-store" });
    if (res.ok) {
      const data = (await res.json()) as { hub?: boolean };
      isStandaloneHub.value = Boolean(data.hub);
    } else {
      isStandaloneHub.value = false;
    }
  } catch {
    isStandaloneHub.value = false;
  }
});

onBeforeUnmount(() => {
  stopStatusWatch?.();
  if (typeof window !== "undefined") {
    window.removeEventListener("online", handleVisibilityOrOnline);
    document.removeEventListener("visibilitychange", handleVisibilityOrOnline);
  }
});
</script>

<template>
  <div class="remote-shell">
    <header class="topbar">
      <UiInline :gap="2">
        <UiBrandLogo :height="24" />
        <span class="brand-sub">hub</span>
        <UiBadge tone="accent">
          <AppIcon name="lock" />
          <span>Noise KK E2EE</span>
        </UiBadge>
      </UiInline>

      <UiInline :gap="2" wrap>
        <UiButton size="sm" appearance="quiet" @click="showPairing = !showPairing">
          <AppIcon name="key-round" />
          <span>{{ showPairing ? "К управлению" : "Ключ и привязка" }}</span>
        </UiButton>
        <UiButton v-if="!isStandaloneHub" size="sm" appearance="quiet" href="/">
          <AppIcon name="server" />
          <span>Оператор</span>
        </UiButton>
        <ThemeSwitcher />
      </UiInline>
    </header>

    <main class="main">
      <div class="content">
        <div v-if="profiles.length && !showPairing" class="profile-bar">
          <UiInline :gap="2" wrap>
            <UiButton
              v-for="p in profiles"
              :key="p.id"
              size="sm"
              shape="pill"
              :active="activeProfile?.id === p.id"
              @click="selectRemoteProfile(p.id)"
            >
              {{ p.name }}
            </UiButton>
          </UiInline>
        </div>

        <PairingCard v-if="showPairing || !activeProfile" @paired="showPairing = false" />

        <template v-else>
          <UiInline justify="between" wrap>
            <div>
              <UiHeading as="h1" size="lg">{{ activeProfile.name }}</UiHeading>
              <UiHint>{{ activeProfile.invitation.hub }}</UiHint>
            </div>
            <UiInline :gap="2" wrap>
              <UiBadge
                :tone="
                  tunnelStatus.state === 'connected'
                    ? 'success'
                    : tunnelStatus.state === 'error'
                      ? 'danger'
                      : 'neutral'
                "
              >
                <UiStatusDot
                  :tone="
                    tunnelStatus.state === 'connected'
                      ? 'success'
                      : tunnelStatus.state === 'error'
                        ? 'danger'
                        : 'warning'
                  "
                />
                <span v-if="tunnelStatus.state === 'connected'">
                  E2E{{ tunnelStatus.latencyMs !== null ? ` · ${tunnelStatus.latencyMs} мс` : "" }}
                </span>
                <span v-else-if="tunnelStatus.state === 'connecting'">Подключение…</span>
                <span v-else-if="tunnelStatus.state === 'reconnecting'">Переподключение…</span>
                <span v-else-if="tunnelStatus.state === 'error'">Нет связи</span>
                <span v-else>Готов</span>
              </UiBadge>
              <UiButton size="sm" appearance="quiet" @click="handleReconnect">
                <AppIcon name="refresh-cw" />
              </UiButton>
            </UiInline>
          </UiInline>

          <RemoteAppsSection
            :profile-id="activeProfile.id"
            :peer="activeProfile.invitation"
            :private-key="privateKeyBytes"
          />
          <RemoteServicesSection :peer="activeProfile.invitation" :private-key="privateKeyBytes" />
          <RemoteEventsSection :peer="activeProfile.invitation" :private-key="privateKeyBytes" />
        </template>
      </div>
    </main>
  </div>
</template>

<style scoped>
.remote-shell {
  min-height: 100dvh;
  display: grid;
  grid-template-rows: auto 1fr;
  background: var(--canvas);
}
.topbar {
  position: sticky;
  top: 0;
  z-index: var(--z-sticky);
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--sp-3);
  padding: var(--sp-2) var(--sp-4);
  border-bottom: 1px solid var(--line);
  background: var(--bg);
  flex-wrap: wrap;
}
.brand-sub {
  color: var(--muted);
  font-weight: 400;
  font-size: var(--fs-xs);
}
.main {
  padding: var(--sp-4);
  min-width: 0;
  overflow-x: hidden;
}
.content {
  max-width: 780px;
  margin: 0 auto;
  display: grid;
  gap: var(--sp-4);
  min-width: 0;
}
.profile-bar {
  display: flex;
  align-items: center;
}
</style>
