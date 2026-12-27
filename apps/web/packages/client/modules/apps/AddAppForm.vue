<script setup lang="ts">
import { ref } from "vue";
import { UiButton } from "../ui/UiButton/index.ts";
import { UiCard } from "../ui/UiCard/index.ts";
import { UiControl } from "../ui/UiControl/index.ts";
import { UiField } from "../ui/UiField/index.ts";
import { UiHeading } from "../ui/UiHeading/index.ts";
import { UiInline } from "../ui/UiInline/index.ts";
import { AppIcon } from "../ui/icons/index.ts";

defineProps<{
  busy: boolean;
}>();

const emit = defineEmits<{
  cancel: [];
  submit: [payload: { id: string; config: Record<string, unknown> }];
}>();

const formId = ref("");
const formRuntime = ref<"docker" | "podman" | "compose" | "process" | "static">("docker");
const formImage = ref("");
const formPort = ref("");
const formArgv = ref("");
const formStaticRoot = ref("./dist");
const formStaticSpa = ref(true);
const formStaticIndex = ref("index.html");
const formStaticBrowse = ref(false);
const formComposeFiles = ref("docker-compose.yml");
const formComposeService = ref("");
const formReadyCheck = ref<"http" | "tcp" | "none">("http");
const formReadyPath = ref("/healthz");
const formStartTimeout = ref("60");
const formStopTimeout = ref("10");
const formVolumes = ref("");
const formEnv = ref("");
const formDependsOn = ref("");
const formApiAccess = ref(false);
const formLifetime = ref<"manual" | "tabs">("manual");
const formAutostart = ref(false);
const formAutostartOrder = ref("0");
const formAutostartDelay = ref("0");
const formRestart = ref<"no" | "on-failure" | "always">("no");

function onSubmit() {
  const id = formId.value.trim();
  if (!id) return;
  const env: Record<string, string> = {};
  for (const line of formEnv.value.split("\n")) {
    const trimmed = line.trim();
    if (!trimmed) continue;
    const idx = trimmed.indexOf("=");
    if (idx > 0) env[trimmed.slice(0, idx).trim()] = trimmed.slice(idx + 1);
  }
  const dependsOn = formDependsOn.value
    .split(",")
    .map((s) => s.trim())
    .filter(Boolean);
  if (formRuntime.value === "static") {
    const root = formStaticRoot.value.trim();
    const index = formStaticIndex.value.trim() || "index.html";
    const config: Record<string, unknown> = {
      id,
      runtime: "static",
      static: {
        ...(root ? { root } : {}),
        ...(formStaticSpa.value ? { spa: true } : {}),
        ...(index !== "index.html" ? { index } : {}),
        ...(formStaticBrowse.value ? { browse: true } : {}),
      },
      ...(dependsOn.length ? { depends_on: dependsOn } : {}),
    };
    emit("submit", { id, config });
    return;
  }
  const portNum = formPort.value.trim() ? Number(formPort.value.trim()) : undefined;
  const config: Record<string, unknown> = {
    id,
    runtime: formRuntime.value,
    lifetime: formLifetime.value,
    grace_seconds: 5,
    ready_check: portNum ? formReadyCheck.value : "none",
    ready_path: formReadyPath.value.trim() || "/healthz",
    start_timeout_seconds: Math.max(1, Number(formStartTimeout.value) || 20),
    stop_timeout_seconds: Math.max(1, Number(formStopTimeout.value) || 5),
    ...(formAutostart.value ? { autostart: true } : {}),
    ...(Number(formAutostartOrder.value)
      ? { autostart_order: Math.trunc(Number(formAutostartOrder.value)) }
      : {}),
    ...(Number(formAutostartDelay.value) > 0
      ? { autostart_delay_seconds: Math.trunc(Number(formAutostartDelay.value)) }
      : {}),
    ...(formRestart.value !== "no" ? { restart: formRestart.value } : {}),
    ...(Object.keys(env).length ? { env } : {}),
    ...(dependsOn.length ? { depends_on: dependsOn } : {}),
  };
  if (formRuntime.value === "docker" || formRuntime.value === "podman") {
    const volumes = formVolumes.value
      .split("\n")
      .map((s) => s.trim())
      .filter(Boolean);
    config.container = {
      image: formImage.value.trim(),
      ...(portNum ? { port: portNum } : {}),
      ...(volumes.length ? { volumes } : {}),
      api_access: formApiAccess.value,
    };
  } else if (formRuntime.value === "compose") {
    const files = formComposeFiles.value
      .split(",")
      .map((s) => s.trim())
      .filter(Boolean);
    config.compose = {
      files,
      ...(formComposeService.value.trim() ? { service: formComposeService.value.trim() } : {}),
      ...(portNum ? { port: portNum } : {}),
      api_access: formApiAccess.value,
    };
  } else {
    config.argv = formArgv.value.trim().split(/\s+/).filter(Boolean);
  }
  emit("submit", { id, config });
}
</script>

<template>
  <UiCard>
    <form class="add-form" @submit.prevent="onSubmit">
      <UiHeading as="h2" size="md">Новое приложение / контейнер</UiHeading>
      <div class="form-grid">
        <UiField v-slot="{ control }" label="ID (DNS-метка)">
          <UiControl v-bind="control" v-model="formId" placeholder="например: grafana" mono />
        </UiField>
        <UiField label="Runtime">
          <select v-model="formRuntime" class="native-select">
            <option value="docker">docker</option>
            <option value="podman">podman</option>
            <option value="compose">compose</option>
            <option value="process">process</option>
            <option value="static">static (SPA / HTML)</option>
          </select>
        </UiField>
        <UiField v-if="formRuntime !== 'static'" label="Lifetime">
          <select v-model="formLifetime" class="native-select">
            <option value="manual">manual</option>
            <option value="tabs">tabs</option>
          </select>
        </UiField>
      </div>

      <div v-if="formRuntime === 'static'" class="form-grid">
        <UiField v-slot="{ control }" label="Каталог со статикой (root)">
          <UiControl v-bind="control" v-model="formStaticRoot" placeholder="./dist" mono />
        </UiField>
        <UiField v-slot="{ control }" label="Индексный файл (index)">
          <UiControl v-bind="control" v-model="formStaticIndex" placeholder="index.html" mono />
        </UiField>
        <UiField label="Режим SPA / листинг">
          <div class="checkbox-stack">
            <label class="checkbox-row">
              <input v-model="formStaticSpa" type="checkbox" />
              <span>SPA fallback (→ /index)</span>
            </label>
            <label class="checkbox-row">
              <input v-model="formStaticBrowse" type="checkbox" />
              <span>Листинг каталога (browse)</span>
            </label>
          </div>
        </UiField>
      </div>

      <div v-if="formRuntime === 'static'" class="form-grid">
        <UiField v-slot="{ control }" label="depends_on (опционально, ID через запятую)">
          <UiControl v-bind="control" v-model="formDependsOn" placeholder="api" mono />
        </UiField>
      </div>

      <div v-else-if="formRuntime === 'docker' || formRuntime === 'podman'" class="form-grid">
        <UiField v-slot="{ control }" label="Образ (image)">
          <UiControl v-bind="control" v-model="formImage" placeholder="nginx:alpine" mono />
        </UiField>
        <UiField v-slot="{ control }" label="Порт контейнера (пусто = фоновый)">
          <UiControl v-bind="control" v-model="formPort" type="number" placeholder="8080" mono />
        </UiField>
        <UiField label="Доступ к AKBUZAT_API">
          <label class="checkbox-row">
            <input v-model="formApiAccess" type="checkbox" />
            <span>Пробросить host-gateway</span>
          </label>
        </UiField>
      </div>

      <div v-else-if="formRuntime === 'compose'" class="form-grid">
        <UiField v-slot="{ control }" label="Compose-файлы (через запятую)">
          <UiControl v-bind="control" v-model="formComposeFiles" mono />
        </UiField>
        <UiField v-slot="{ control }" label="Сервис (опционально)">
          <UiControl v-bind="control" v-model="formComposeService" placeholder="web" mono />
        </UiField>
        <UiField v-slot="{ control }" label="HTTP-порт (опционально)">
          <UiControl v-bind="control" v-model="formPort" type="number" placeholder="8080" mono />
        </UiField>
      </div>

      <div v-else class="form-grid">
        <UiField v-slot="{ control }" label="Команда (argv через пробел)">
          <UiControl v-bind="control" v-model="formArgv" placeholder="node server.mjs {port}" mono />
        </UiField>
      </div>

      <template v-if="formRuntime !== 'static'">
        <div class="form-grid">
          <UiField label="Проверка готовности">
            <select v-model="formReadyCheck" class="native-select">
              <option value="http">http</option>
              <option value="tcp">tcp</option>
              <option value="none">none</option>
            </select>
          </UiField>
          <UiField v-slot="{ control }" label="HTTP ready_path">
            <UiControl v-bind="control" v-model="formReadyPath" placeholder="/healthz" mono />
          </UiField>
          <UiField v-slot="{ control }" label="Таймаут старта / стопа (с)">
            <UiInline :gap="2">
              <UiControl v-bind="control" v-model="formStartTimeout" type="number" min="1" mono />
              <UiControl v-model="formStopTimeout" type="number" min="1" mono />
            </UiInline>
          </UiField>
        </div>

        <div class="form-grid">
          <UiField v-slot="{ control }" label="depends_on (ID через запятую)">
            <UiControl v-bind="control" v-model="formDependsOn" placeholder="postgres, redis" mono />
          </UiField>
          <UiField
            v-if="formRuntime === 'docker' || formRuntime === 'podman'"
            label="Volumes (по строке)"
          >
            <textarea v-model="formVolumes" class="native-textarea" rows="2" placeholder="./data:/data" />
          </UiField>
          <UiField label="Переменные окружения (KEY=VAL по строке)">
            <textarea
              v-model="formEnv"
              class="native-textarea"
              rows="2"
              placeholder="NODE_ENV=production"
            />
          </UiField>
        </div>

        <div class="form-grid">
          <UiField label="Автозагрузка Akbuzat">
            <label class="checkbox-row">
              <input v-model="formAutostart" type="checkbox" />
              <span>Поднимать при старте демона</span>
            </label>
          </UiField>
          <UiField label="Перезапуск при падении">
            <select v-model="formRestart" class="native-select">
              <option value="no">no (не перезапускать)</option>
              <option value="on-failure">on-failure (при ошибке)</option>
              <option value="always">always (всегда)</option>
            </select>
          </UiField>
          <UiField v-slot="{ control }" label="Порядок / задержка старта (с)">
            <UiInline :gap="2">
              <UiControl v-bind="control" v-model="formAutostartOrder" type="number" mono />
              <UiControl v-model="formAutostartDelay" type="number" min="0" mono />
            </UiInline>
          </UiField>
        </div>
      </template>

      <UiInline justify="end" :gap="2">
        <UiButton type="button" size="sm" appearance="quiet" @click="emit('cancel')">
          Отмена
        </UiButton>
        <UiButton type="submit" size="sm" appearance="solid" tone="accent" :busy="busy">
          <AppIcon name="plus" />
          <span>Сохранить и применить</span>
        </UiButton>
      </UiInline>
    </form>
  </UiCard>
</template>

<style scoped>
.add-form {
  display: grid;
  gap: var(--sp-3);
}
.form-grid {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: var(--sp-3);
  align-items: start;
}
.native-select,
.native-textarea {
  width: 100%;
  padding: 7px 10px;
  border: 1px solid var(--line);
  border-radius: var(--r-md);
  background: var(--bg-sunken);
  color: var(--text);
  font-family: var(--mono);
  font-size: var(--fs-xs);
}
.checkbox-stack {
  display: grid;
  gap: 2px;
}
.checkbox-row {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  font-size: var(--fs-xs);
  color: var(--text);
  padding-top: 6px;
}
@media (max-width: 680px) {
  .form-grid {
    grid-template-columns: 1fr;
  }
}
</style>
