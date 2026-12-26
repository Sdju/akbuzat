<script setup lang="ts">
import { ref } from "vue";
import { PairingCard, useRemotePairing } from "../remote-pairing/index.ts";
import { ThemeSwitcher } from "../theme/index.ts";
import { UiBadge } from "../ui/UiBadge/index.ts";
import { UiButton } from "../ui/UiButton/index.ts";
import { UiHeading } from "../ui/UiHeading/index.ts";
import { UiHint } from "../ui/UiHint/index.ts";
import { UiInline } from "../ui/UiInline/index.ts";
import { AppIcon } from "../ui/icons/index.ts";
import RemoteAppsSection from "./RemoteAppsSection.vue";
import RemoteEventsSection from "./RemoteEventsSection.vue";
import RemoteServicesSection from "./RemoteServicesSection.vue";

const { activeProfile, privateKeyBytes, profiles, selectRemoteProfile } = useRemotePairing();
const showPairing = ref(!activeProfile.value);
</script>

<template>
  <div class="remote-shell">
    <header class="topbar">
      <UiInline :gap="2">
        <img src="/favicon.svg" alt="" width="24" height="24" />
        <span class="brand-name">akbuzat<span class="brand-sub">hub</span></span>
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
        <UiButton size="sm" appearance="quiet" href="/">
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
          </UiInline>

          <RemoteAppsSection :peer="activeProfile.invitation" :private-key="privateKeyBytes" />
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
.brand-name {
  font-weight: 600;
  font-size: var(--fs-md);
}
.brand-sub {
  margin-left: 6px;
  color: var(--muted);
  font-weight: 400;
  font-size: var(--fs-xs);
}
.main {
  padding: var(--sp-4);
}
.content {
  max-width: 760px;
  margin: 0 auto;
  display: grid;
  gap: var(--sp-4);
}
.profile-bar {
  display: flex;
  align-items: center;
}
</style>
