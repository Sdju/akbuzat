<script setup lang="ts">
import { computed, ref } from "vue";
import type { PeerInvitation } from "@akbuzat/core/modules/protocol/index.ts";
import { REMOTE_PERMISSION_TEMPLATES } from "@akbuzat/core/modules/protocol/index.ts";
import { copyToClipboard } from "../../common/format.ts";
import { pairClient } from "../operator-api/index.ts";
import { UiBadge } from "../ui/UiBadge/index.ts";
import { UiButton } from "../ui/UiButton/index.ts";
import { UiCard } from "../ui/UiCard/index.ts";
import { UiControl } from "../ui/UiControl/index.ts";
import { UiField } from "../ui/UiField/index.ts";
import { UiHeading } from "../ui/UiHeading/index.ts";
import { UiHint } from "../ui/UiHint/index.ts";
import { UiInline } from "../ui/UiInline/index.ts";
import { UiMessage } from "../ui/UiMessage/index.ts";
import { AppIcon } from "../ui/icons/index.ts";

const props = defineProps<{
  knownApps: string[];
  knownServices: string[];
}>();

const emit = defineEmits<{
  paired: [result: { id: string; invitation: PeerInvitation; qrDataUrl: string | null }];
}>();

const clientId = ref("");
const hubUrl = ref("ws://127.0.0.1:4181");
const publicKey = ref("");
const customPermissions = ref("");
const selectedPermissions = ref<string[]>([]);
const busy = ref(false);
const error = ref("");
const lastResult = ref<{ id: string; invitationJson: string; qrDataUrl: string | null } | null>(
  null,
);
const copied = ref(false);

const quickPermissions = computed(() => {
  const list: string[] = [];
  for (const app of props.knownApps) {
    list.push(`apps.get.${app}`, `apps.start.${app}`, `apps.stop.${app}`);
  }
  for (const svc of props.knownServices) {
    list.push(`services.${svc}`);
  }
  list.push("events.subscribe.@operator.demo.done");
  return list;
});

function togglePermission(perm: string) {
  const idx = selectedPermissions.value.indexOf(perm);
  if (idx >= 0) selectedPermissions.value.splice(idx, 1);
  else selectedPermissions.value.push(perm);
}

async function submit() {
  error.value = "";
  const extra = customPermissions.value
    .split(/[\s,]+/)
    .map((s) => s.trim())
    .filter(Boolean);
  const permissions = [...new Set([...selectedPermissions.value, ...extra])];

  busy.value = true;
  try {
    const id = clientId.value.trim();
    const res = await pairClient({
      id,
      hub: hubUrl.value.trim(),
      publicKey: publicKey.value.trim(),
      permissions,
    });
    lastResult.value = {
      id,
      invitationJson: JSON.stringify(res.invitation),
      qrDataUrl: res.qrDataUrl,
    };
    emit("paired", { id, invitation: res.invitation, qrDataUrl: res.qrDataUrl });
    clientId.value = "";
    publicKey.value = "";
    customPermissions.value = "";
    selectedPermissions.value = [];
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err);
  } finally {
    busy.value = false;
  }
}

async function copyInvitation() {
  if (!lastResult.value) return;
  copied.value = await copyToClipboard(lastResult.value.invitationJson);
  setTimeout(() => {
    copied.value = false;
  }, 1500);
}
</script>

<template>
  <UiCard>
    <UiHeading as="h2" size="sm">Привязать удалённый клиент</UiHeading>
    <UiHint>
      Откройте удалённый клиент (/remote.html) на телефоне или другом ПК, скопируйте его публичный
      ключ (64 hex) и выдайте минимально необходимые права.
    </UiHint>

    <form class="pair-form" @submit.prevent="submit">
      <div class="row-two">
        <UiField label="ID клиента" hint="Только a-z, 0-9 и дефис, например phone" required>
          <UiControl v-model="clientId" mono placeholder="phone" />
        </UiField>
        <UiField label="Адрес Hub Relay" hint="wss://host или ws://127.0.0.1:4181" required>
          <UiControl v-model="hubUrl" mono placeholder="ws://127.0.0.1:4181" />
        </UiField>
      </div>

      <UiField label="Публичный ключ клиента (64 hex)" required>
        <UiControl
          v-model="publicKey"
          mono
          placeholder="Вставьте 64-символьный hex ключ из remote.html или remote init"
        />
      </UiField>

      <div v-if="quickPermissions.length" class="quick-perms">
        <span class="label">Быстрый выбор прав</span>
        <UiInline :gap="1" wrap>
          <UiButton
            v-for="perm in quickPermissions"
            :key="perm"
            size="sm"
            shape="pill"
            :active="selectedPermissions.includes(perm)"
            @click="togglePermission(perm)"
          >
            {{ perm }}
          </UiButton>
        </UiInline>
      </div>

      <UiField
        label="Дополнительные права (через пробел или запятую)"
        :hint="REMOTE_PERMISSION_TEMPLATES.map((t) => t.prefix + '…').join(' · ')"
      >
        <UiControl
          v-model="customPermissions"
          mono
          placeholder="events.subscribe.myide.build.done"
        />
      </UiField>

      <UiMessage v-if="error" tone="danger">{{ error }}</UiMessage>

      <div>
        <UiButton
          type="submit"
          appearance="solid"
          tone="accent"
          :busy="busy"
          :disabled="!clientId.trim() || !publicKey.trim()"
        >
          <AppIcon name="plus" />
          <span>Создать привязку и приглашение</span>
        </UiButton>
      </div>
    </form>

    <div v-if="lastResult" class="invite-box">
      <UiInline justify="between" wrap>
        <UiBadge tone="success">Приглашение для {{ lastResult.id }} создано</UiBadge>
        <UiButton size="sm" @click="copyInvitation">
          <AppIcon :name="copied ? 'check' : 'copy'" />
          <span>{{ copied ? "Скопировано" : "Скопировать JSON" }}</span>
        </UiButton>
      </UiInline>
      <div class="invite-grid">
        <img
          v-if="lastResult.qrDataUrl"
          :src="lastResult.qrDataUrl"
          :alt="`QR приглашение для ${lastResult.id}`"
          class="qr-image"
        />
        <pre class="invite-json"><code>{{ lastResult.invitationJson }}</code></pre>
      </div>
    </div>
  </UiCard>
</template>

<style scoped>
.pair-form {
  display: grid;
  gap: var(--sp-3);
}
.row-two {
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: var(--sp-3);
}
.quick-perms {
  display: grid;
  gap: 6px;
}
.label {
  color: var(--muted);
  font-size: var(--fs-2xs);
  letter-spacing: var(--track-label);
  text-transform: uppercase;
}
.invite-box {
  display: grid;
  gap: var(--sp-3);
  padding: var(--sp-3);
  border: 1px solid var(--line-strong);
  border-radius: var(--r-md);
  background: var(--bg-sunken);
}
.invite-grid {
  display: flex;
  align-items: flex-start;
  gap: var(--sp-4);
  flex-wrap: wrap;
}
.qr-image {
  width: 196px;
  height: 196px;
  image-rendering: pixelated;
  border-radius: var(--r-sm);
  background: #ffffff;
  padding: 6px;
}
.invite-json {
  flex: 1;
  min-width: 240px;
  margin: 0;
  padding: var(--sp-2);
  border: 1px solid var(--line);
  border-radius: var(--r-sm);
  font-family: var(--mono);
  font-size: var(--fs-2xs);
  word-break: break-all;
  white-space: pre-wrap;
}
@media (max-width: 680px) {
  .row-two {
    grid-template-columns: 1fr;
  }
}
</style>
