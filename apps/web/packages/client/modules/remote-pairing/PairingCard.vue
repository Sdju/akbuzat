<script setup lang="ts">
import { computed, onBeforeUnmount, ref } from "vue";
import { copyToClipboard, shortKey } from "../../common/format.ts";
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
import { decodeQrFromImageFile, isQrDetectionSupported, scanQrFromVideo } from "./qr-decode.ts";
import { useRemotePairing } from "./store.ts";

const emit = defineEmits<{ paired: [] }>();

const {
  publicKeyHex,
  profiles,
  activeProfileId,
  addRemoteProfile,
  removeRemoteProfile,
  selectRemoteProfile,
  regenerateIdentity,
} = useRemotePairing();

const profileName = ref("");
const invitationText = ref("");
const copiedKey = ref(false);
const copiedCmd = ref(false);
const confirmRegen = ref(false);
const confirmRemoveId = ref<string | null>(null);
const error = ref("");
const info = ref("");
const scanning = ref(false);
const videoRef = ref<HTMLVideoElement | null>(null);
let scanController: AbortController | null = null;
let mediaStream: MediaStream | null = null;

const qrSupported = isQrDetectionSupported();
const detectedHubUrl = computed(() => {
  if (typeof window === "undefined") return "ws://127.0.0.1:4181";
  const proto = window.location.protocol === "https:" ? "wss:" : "ws:";
  return `${proto}//${window.location.host}`;
});
const pairCommand = computed(
  () =>
    `akbuzat clients pair phone ${detectedHubUrl.value} ${publicKeyHex.value} apps.get.myide apps.start.myide apps.stop.myide apps.proxy.myide`,
);

async function copyKey() {
  copiedKey.value = await copyToClipboard(publicKeyHex.value);
  setTimeout(() => {
    copiedKey.value = false;
  }, 1500);
}

async function copyPairCommand() {
  copiedCmd.value = await copyToClipboard(pairCommand.value);
  setTimeout(() => {
    copiedCmd.value = false;
  }, 1500);
}

function submitInvitation() {
  error.value = "";
  info.value = "";
  try {
    const added = addRemoteProfile(profileName.value, invitationText.value);
    profileName.value = "";
    invitationText.value = "";
    info.value = `ПК «${added.name}» добавлен`;
    emit("paired");
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err);
  }
}

async function handleFileUpload(event: Event) {
  const input = event.target as HTMLInputElement;
  const file = input.files?.[0];
  input.value = "";
  if (!file) return;
  error.value = "";
  try {
    invitationText.value = await decodeQrFromImageFile(file);
    info.value = "QR-код распознан, нажмите «Сохранить ПК»";
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err);
  }
}

function stopCamera() {
  scanController?.abort();
  scanController = null;
  if (mediaStream) {
    for (const track of mediaStream.getTracks()) track.stop();
    mediaStream = null;
  }
  scanning.value = false;
}

async function startCamera() {
  error.value = "";
  if (!navigator.mediaDevices?.getUserMedia) {
    error.value = "Доступ к камере недоступен в этом контексте";
    return;
  }
  try {
    mediaStream = await navigator.mediaDevices.getUserMedia({
      video: { facingMode: "environment" },
    });
    scanning.value = true;
    await new Promise((resolve) => requestAnimationFrame(resolve));
    const video = videoRef.value;
    if (!video) {
      stopCamera();
      return;
    }
    video.srcObject = mediaStream;
    await video.play();
    scanController = new AbortController();
    const decoded = await scanQrFromVideo(video, scanController.signal);
    invitationText.value = decoded;
    info.value = "QR-код отсканирован, нажмите «Сохранить ПК»";
    stopCamera();
  } catch (err) {
    stopCamera();
    if (err instanceof Error && err.message !== "Сканирование отменено") {
      error.value = err.message;
    }
  }
}

onBeforeUnmount(stopCamera);
</script>

<template>
  <div class="pairing-grid">
    <UiCard>
      <UiInline justify="between" wrap>
        <UiInline :gap="2">
          <AppIcon name="key-round" />
          <UiHeading as="h2" size="sm">Ключ этого устройства (X25519)</UiHeading>
        </UiInline>
        <UiInline v-if="confirmRegen" :gap="1">
          <UiButton
            size="sm"
            appearance="solid"
            tone="danger"
            @click="
              regenerateIdentity();
              confirmRegen = false;
            "
          >
            Сбросить ключ
          </UiButton>
          <UiButton size="sm" appearance="quiet" @click="confirmRegen = false">Отмена</UiButton>
        </UiInline>
        <UiButton v-else size="sm" appearance="quiet" tone="danger" @click="confirmRegen = true">
          Перегенерировать
        </UiButton>
      </UiInline>

      <UiHint>
        Приватный ключ хранится только в этом браузере. Передайте публичный ключ на ПК в «Клиенты и
        QR» или через CLI.
      </UiHint>

      <div class="key-box">
        <code class="key-hex">{{ publicKeyHex }}</code>
        <UiButton size="sm" @click="copyKey">
          <AppIcon :name="copiedKey ? 'check' : 'copy'" />
          <span>{{ copiedKey ? "Скопировано" : "Ключ" }}</span>
        </UiButton>
      </div>

      <UiInline justify="between" wrap>
        <UiHint as="span">Пример команды привязки на ПК:</UiHint>
        <UiButton size="sm" appearance="quiet" @click="copyPairCommand">
          <AppIcon :name="copiedCmd ? 'check' : 'copy'" />
          <span>{{ copiedCmd ? "Скопировано" : "Команда CLI" }}</span>
        </UiButton>
      </UiInline>
      <pre class="cmd-preview"><code>{{ pairCommand }}</code></pre>
    </UiCard>

    <UiCard>
      <UiHeading as="h2" size="sm">Добавить ПК по приглашению или QR</UiHeading>
      <form class="invite-form" @submit.prevent="submitInvitation">
        <UiField v-slot="{ control }" label="Имя ПК (для списка)">
          <UiControl v-bind="control" v-model="profileName" placeholder="Рабочий ноутбук" />
        </UiField>

        <UiField v-slot="{ control }" label="JSON-приглашение { hub, route, public }" required>
          <UiControl
            v-bind="control"
            v-model="invitationText"
            as="textarea"
            rows="3"
            mono
            placeholder='{"hub":"wss://...","route":"...","public":[...]}'
          />
        </UiField>

        <UiInline :gap="2" wrap>
          <UiButton
            type="submit"
            appearance="solid"
            tone="accent"
            :disabled="!invitationText.trim()"
          >
            <AppIcon name="plus" />
            <span>Сохранить ПК</span>
          </UiButton>

          <UiButton v-if="qrSupported && !scanning" size="sm" @click="startCamera">
            <AppIcon name="camera" />
            <span>Сканировать QR</span>
          </UiButton>
          <UiButton v-if="scanning" size="sm" tone="danger" @click="stopCamera">
            Остановить камеру
          </UiButton>

          <label v-if="qrSupported" class="file-btn">
            <AppIcon name="upload" />
            <span>Фото / PNG с QR</span>
            <input type="file" accept="image/*" hidden @change="handleFileUpload" />
          </label>
        </UiInline>
      </form>

      <video v-if="scanning" ref="videoRef" class="camera-preview" playsinline muted />
      <UiMessage v-if="error" tone="danger">{{ error }}</UiMessage>
      <UiMessage v-if="info" tone="success">{{ info }}</UiMessage>
    </UiCard>

    <UiCard v-if="profiles.length">
      <UiHeading as="h2" size="sm">Сохранённые ПК ({{ profiles.length }})</UiHeading>
      <div class="profiles-list">
        <div
          v-for="profile in profiles"
          :key="profile.id"
          class="profile-row"
          :class="{ active: profile.id === activeProfileId }"
        >
          <button type="button" class="profile-select" @click="selectRemoteProfile(profile.id)">
            <span class="profile-name">{{ profile.name }}</span>
            <UiInline :gap="1" wrap>
              <UiBadge mono>{{ profile.invitation.hub }}</UiBadge>
              <UiBadge mono>route {{ shortKey(profile.invitation.route, 8, 6) }}</UiBadge>
            </UiInline>
          </button>
          <UiInline v-if="confirmRemoveId === profile.id" :gap="1">
            <UiButton
              size="sm"
              appearance="solid"
              tone="danger"
              @click="
                removeRemoteProfile(profile.id);
                confirmRemoveId = null;
              "
            >
              Удалить
            </UiButton>
            <UiButton size="sm" appearance="quiet" @click="confirmRemoveId = null">Отмена</UiButton>
          </UiInline>
          <UiButton
            v-else
            size="sm"
            shape="icon"
            tone="danger"
            title="Удалить профиль"
            @click="confirmRemoveId = profile.id"
          >
            <AppIcon name="trash-2" />
          </UiButton>
        </div>
      </div>
    </UiCard>
  </div>
</template>

<style scoped>
.pairing-grid {
  display: grid;
  gap: var(--sp-3);
  min-width: 0;
}
.key-box {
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
.key-hex {
  font-family: var(--mono);
  font-size: var(--fs-2xs);
  color: var(--accent);
  word-break: break-all;
}
.cmd-preview {
  margin: 0;
  padding: var(--sp-2);
  border: 1px solid var(--line);
  border-radius: var(--r-sm);
  background: var(--bg-sunken);
  font-family: var(--mono);
  font-size: var(--fs-2xs);
  color: var(--muted);
  overflow-x: auto;
}
.invite-form {
  display: grid;
  gap: var(--sp-3);
}
.file-btn {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  min-height: var(--control-h-sm);
  padding: 0 10px;
  border: 1px solid var(--line);
  border-radius: var(--r-sm);
  font-size: var(--fs-xs);
  cursor: pointer;
}
.file-btn:hover {
  border-color: var(--line-strong);
  background: var(--hover);
}
.camera-preview {
  width: 100%;
  max-height: 240px;
  border-radius: var(--r-md);
  border: 1px solid var(--line);
  background: var(--bg-sunken);
  object-fit: cover;
}
.profiles-list {
  display: grid;
  gap: var(--sp-2);
}
.profile-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--sp-2);
  padding: var(--sp-2) var(--sp-3);
  border: 1px solid var(--line);
  border-radius: var(--r-md);
  background: var(--bg-sunken);
}
.profile-row.active {
  border-color: var(--accent);
}
.profile-select {
  flex: 1;
  display: grid;
  gap: 4px;
  text-align: left;
}
.profile-name {
  font-weight: 500;
  color: var(--text);
}
</style>
