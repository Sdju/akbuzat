<script setup lang="ts">
import { computed, ref, watch } from "vue";
import {
  AkbuzatRpcError,
  describeRpcError,
  isHex64,
  isValidAkbuzatId,
  validateHubUrl,
  type PeerInvitation,
} from "@akbuzat/core/modules/protocol/index.ts";
import { pairClient } from "../operator-api/index.ts";
import { UiButton } from "../ui/UiButton/index.ts";
import { UiCard } from "../ui/UiCard/index.ts";
import { UiControl } from "../ui/UiControl/index.ts";
import { UiField } from "../ui/UiField/index.ts";
import { UiHeading } from "../ui/UiHeading/index.ts";
import { UiHint } from "../ui/UiHint/index.ts";
import { UiInline } from "../ui/UiInline/index.ts";
import { UiMessage } from "../ui/UiMessage/index.ts";
import { AppIcon } from "../ui/icons/index.ts";

type AccessPreset = "viewer" | "control" | "full" | "custom";

const ACCESS_PRESETS: Array<{ id: Exclude<AccessPreset, "custom">; title: string; desc: string }> =
  [
    { id: "viewer", title: "Только просмотр", desc: "Видеть статус приложений" },
    {
      id: "control",
      title: "Управление и E2E Proxy",
      desc: "Запуск, остановка и открытие приложений",
    },
    { id: "full", title: "Полный доступ", desc: "Приложения, E2E Proxy, сервисы и события" },
  ];

const props = defineProps<{
  knownApps: string[];
  knownServices: string[];
  defaultHubUrl?: string | null;
}>();

const emit = defineEmits<{
  paired: [result: { id: string; invitation: PeerInvitation; qrDataUrl: string | null }];
}>();

const clientId = ref("");
const publicKey = ref("");
const hubUrl = ref(props.defaultHubUrl || "ws://127.0.0.1:4181");
const hubTouched = ref(false);
const preset = ref<AccessPreset>("control");
const showAdvanced = ref(false);
const selectedPermissions = ref<string[]>([]);
const customPermissions = ref("");
const busy = ref(false);
const error = ref("");

watch(
  () => props.defaultHubUrl,
  (next) => {
    if (next && !hubTouched.value) {
      hubUrl.value = next;
    }
  },
);

function scopesForPreset(kind: AccessPreset): string[] {
  if (kind === "viewer") {
    return props.knownApps.map((app) => `apps.get.${app}`);
  }
  if (kind === "control") {
    return props.knownApps.flatMap((app) => [
      `apps.get.${app}`,
      `apps.start.${app}`,
      `apps.stop.${app}`,
      `apps.proxy.${app}`,
    ]);
  }
  if (kind === "full") {
    return [
      ...props.knownApps.flatMap((app) => [
        `apps.get.${app}`,
        `apps.start.${app}`,
        `apps.stop.${app}`,
        `apps.proxy.${app}`,
      ]),
      ...props.knownServices.map((svc) => `services.${svc}`),
      "events.subscribe.@operator.demo.done",
    ];
  }
  return selectedPermissions.value;
}

watch(
  [() => props.knownApps, () => props.knownServices, preset],
  () => {
    if (preset.value !== "custom") {
      selectedPermissions.value = scopesForPreset(preset.value);
    }
  },
  { immediate: true },
);

const allAvailableScopes = computed(() => [
  ...props.knownApps.flatMap((app) => [
    `apps.get.${app}`,
    `apps.start.${app}`,
    `apps.stop.${app}`,
    `apps.proxy.${app}`,
  ]),
  ...props.knownServices.map((svc) => `services.${svc}`),
  "events.subscribe.@operator.demo.done",
]);

const effectivePermissions = computed(() => {
  const extra = customPermissions.value
    .split(/[\s,]+/)
    .map((s) => s.trim())
    .filter(Boolean);
  return [...new Set([...selectedPermissions.value, ...extra])];
});

const idError = computed(() => {
  const v = clientId.value.trim();
  if (!v) return undefined;
  return isValidAkbuzatId(v)
    ? undefined
    : "Только строчные латинские буквы, цифры и дефис (например: phone)";
});

const hubError = computed(() => {
  const v = hubUrl.value.trim();
  if (!v) return "Укажите адрес Hub";
  try {
    validateHubUrl(v);
    return undefined;
  } catch (err) {
    return err instanceof Error ? err.message : "Некорректный адрес Hub";
  }
});

const keyError = computed(() => {
  const v = publicKey.value.trim();
  if (!v) return undefined;
  return isHex64(v) ? undefined : `Нужно ровно 64 hex-символа (сейчас ${v.length})`;
});

const canSubmit = computed(
  () =>
    Boolean(clientId.value.trim() && publicKey.value.trim()) &&
    !idError.value &&
    !hubError.value &&
    !keyError.value,
);

function selectPreset(next: Exclude<AccessPreset, "custom">) {
  preset.value = next;
  selectedPermissions.value = scopesForPreset(next);
}

function toggleScope(scope: string) {
  preset.value = "custom";
  const idx = selectedPermissions.value.indexOf(scope);
  if (idx >= 0) selectedPermissions.value.splice(idx, 1);
  else selectedPermissions.value.push(scope);
}

async function submit() {
  if (!canSubmit.value) return;
  error.value = "";
  busy.value = true;
  try {
    const id = clientId.value.trim();
    const res = await pairClient({
      id,
      hub: validateHubUrl(hubUrl.value),
      publicKey: publicKey.value.trim(),
      permissions: effectivePermissions.value,
    });
    emit("paired", { id, invitation: res.invitation, qrDataUrl: res.qrDataUrl });
    clientId.value = "";
    publicKey.value = "";
    customPermissions.value = "";
  } catch (err) {
    error.value =
      err instanceof AkbuzatRpcError
        ? describeRpcError(err.code, err.message)
        : err instanceof Error
          ? err.message
          : String(err);
  } finally {
    busy.value = false;
  }
}
</script>

<template>
  <UiCard>
    <UiInline justify="between" wrap>
      <div>
        <UiHeading as="h2" size="md">Новое устройство</UiHeading>
        <UiHint>
          Откройте Hub-клиент на телефоне или другом ПК, скопируйте ключ устройства и вставьте его
          сюда.
        </UiHint>
      </div>
      <UiButton size="sm" appearance="quiet" href="/remote.html">
        <AppIcon name="external-link" />
        <span>Открыть Hub-клиент</span>
      </UiButton>
    </UiInline>

    <form class="pair-form" @submit.prevent="submit">
      <div class="row-main">
        <UiField
          v-slot="{ control }"
          label="Имя устройства"
          hint="Например: phone или laptop"
          :error="idError"
          required
        >
          <UiControl v-bind="control" v-model="clientId" mono placeholder="phone" />
        </UiField>

        <UiField
          v-slot="{ control }"
          label="Ключ устройства"
          :error="keyError"
          required
        >
          <UiControl
            v-bind="control"
            v-model="publicKey"
            mono
            placeholder="Вставьте 64-символьный ключ…"
          />
        </UiField>
      </div>

      <UiField
        v-slot="{ control }"
        label="Адрес Hub Relay"
        hint="Для доступа с телефона укажите wss://hub.example.com (можно задать по умолчанию в [hub] akbuzat.toml)"
        :error="hubError"
        required
      >
        <UiControl
          v-bind="control"
          v-model="hubUrl"
          mono
          placeholder="wss://hub.example.com"
          @input="hubTouched = true"
        />
      </UiField>

      <div class="access-section">
        <span class="section-label">Уровень доступа</span>
        <div class="preset-grid">
          <button
            v-for="item in ACCESS_PRESETS"
            :key="item.id"
            type="button"
            class="preset-card"
            :class="{ active: preset === item.id }"
            @click="selectPreset(item.id)"
          >
            <span class="preset-title">{{ item.title }}</span>
            <span class="preset-desc">{{ item.desc }}</span>
          </button>
        </div>
      </div>

      <div>
        <UiButton size="sm" appearance="quiet" @click="showAdvanced = !showAdvanced">
          <AppIcon :name="showAdvanced ? 'chevron-up' : 'chevron-down'" />
          <span>
            {{ showAdvanced ? "Скрыть точечные права" : "Точечная настройка прав" }}
          </span>
        </UiButton>
      </div>

      <div v-if="showAdvanced" class="advanced-box">
        <div v-if="allAvailableScopes.length" class="scope-picker">
          <span class="section-label">Точечный выбор прав</span>
          <UiInline :gap="1" wrap>
            <UiButton
              v-for="scope in allAvailableScopes"
              :key="scope"
              size="sm"
              shape="pill"
              :active="selectedPermissions.includes(scope)"
              @click="toggleScope(scope)"
            >
              {{ scope }}
            </UiButton>
          </UiInline>
        </div>

        <UiField
          v-slot="{ control }"
          label="Дополнительные права вручную"
          hint="Через пробел или запятую, например events.subscribe.myide.build.done"
        >
          <UiControl
            v-bind="control"
            v-model="customPermissions"
            mono
            placeholder="events.subscribe.myide.build.done"
          />
        </UiField>
      </div>

      <UiMessage v-if="error" tone="danger">{{ error }}</UiMessage>

      <div>
        <UiButton
          type="submit"
          appearance="solid"
          tone="accent"
          :busy="busy"
          :disabled="!canSubmit"
        >
          <AppIcon name="qr-code" />
          <span>Создать QR-приглашение</span>
        </UiButton>
      </div>
    </form>
  </UiCard>
</template>

<style scoped>
.pair-form {
  display: grid;
  gap: var(--sp-3);
}
.row-main {
  display: grid;
  grid-template-columns: 220px minmax(0, 1fr);
  gap: var(--sp-3);
  align-items: start;
}
.access-section {
  display: grid;
  gap: var(--sp-2);
}
.section-label {
  color: var(--muted);
  font-size: var(--fs-2xs);
  letter-spacing: var(--track-label);
  text-transform: uppercase;
}
.preset-grid {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: var(--sp-2);
}
.preset-card {
  display: grid;
  gap: 2px;
  text-align: left;
  padding: var(--sp-2) var(--sp-3);
  border: 1px solid var(--line);
  border-radius: var(--r-md);
  background: var(--bg-sunken);
  transition:
    border-color var(--t-fast),
    background var(--t-fast);
}
.preset-card:hover {
  border-color: var(--line-strong);
  background: var(--hover);
}
.preset-card.active {
  border-color: var(--accent);
  background: var(--active);
}
.preset-title {
  font-size: var(--fs-xs);
  font-weight: 500;
  color: var(--text);
}
.preset-desc {
  font-size: var(--fs-2xs);
  color: var(--muted);
}
.advanced-box {
  display: grid;
  gap: var(--sp-3);
  padding: var(--sp-3);
  border: 1px solid var(--line);
  border-radius: var(--r-md);
  background: var(--bg-sunken);
}
.scope-picker {
  display: grid;
  gap: var(--sp-2);
}
@media (max-width: 720px) {
  .row-main,
  .preset-grid {
    grid-template-columns: 1fr;
  }
}
</style>
