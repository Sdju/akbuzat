<script setup lang="ts">
import { onMounted, ref } from "vue";
import { callService, cancelService, listServices } from "../operator-api/index.ts";
import { UiBadge } from "../ui/UiBadge/index.ts";
import { UiButton } from "../ui/UiButton/index.ts";
import { UiCard } from "../ui/UiCard/index.ts";
import { UiControl } from "../ui/UiControl/index.ts";
import { UiField } from "../ui/UiField/index.ts";
import { UiHeading } from "../ui/UiHeading/index.ts";
import { UiHint } from "../ui/UiHint/index.ts";
import { UiInline } from "../ui/UiInline/index.ts";
import { UiJsonView } from "../ui/UiJsonView/index.ts";
import { UiMessage } from "../ui/UiMessage/index.ts";
import { AppIcon } from "../ui/icons/index.ts";

const methods = ref<string[]>([]);
const selectedMethod = ref("");
const paramsText = ref('{\n  "value": "hello"\n}');
const operationId = ref("");
const running = ref(false);
const activeOperation = ref<string | null>(null);
const error = ref("");
const result = ref<unknown>(undefined);
const elapsedMs = ref<number | null>(null);

async function loadMethods() {
  try {
    methods.value = await listServices();
    if (!selectedMethod.value && methods.value.length) {
      selectedMethod.value = methods.value[0]!;
    }
    error.value = "";
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err);
  }
}

async function runCall() {
  if (!selectedMethod.value) return;
  error.value = "";
  result.value = undefined;
  elapsedMs.value = null;

  let parsedParams: Record<string, unknown>;
  try {
    const parsed = JSON.parse(paramsText.value.trim() || "{}");
    if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) {
      throw new Error("Параметры должны быть JSON-объектом");
    }
    parsedParams = parsed as Record<string, unknown>;
  } catch (err) {
    error.value = err instanceof Error ? err.message : "Некорректный JSON параметров";
    return;
  }

  const op = operationId.value.trim() || undefined;
  running.value = true;
  activeOperation.value = op ?? null;
  const started = performance.now();
  try {
    result.value = await callService(selectedMethod.value, parsedParams, op);
    elapsedMs.value = Math.round(performance.now() - started);
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err);
  } finally {
    running.value = false;
    activeOperation.value = null;
  }
}

async function handleCancel() {
  if (!activeOperation.value) return;
  try {
    await cancelService(activeOperation.value);
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err);
  }
}

onMounted(() => void loadMethods());
</script>

<template>
  <section class="panel-stack">
    <UiInline justify="between" wrap>
      <div>
        <UiHeading as="h1" size="lg">Сервисы</UiHeading>
        <UiHint>Вызов зарегистрированных STDIO и HTTP сервисов через JSON-RPC.</UiHint>
      </div>
      <UiButton size="sm" @click="loadMethods">
        <AppIcon name="refresh-cw" />
        <span>Обновить методы</span>
      </UiButton>
    </UiInline>

    <UiCard>
      <form class="service-form" @submit.prevent="runCall">
        <div class="row-two">
          <UiField label="Метод сервиса" required>
            <UiControl v-model="selectedMethod" as="select" mono>
              <option value="" disabled>Выберите метод…</option>
              <option v-for="m in methods" :key="m" :value="m">{{ m }}</option>
            </UiControl>
          </UiField>
          <UiField label="ID операции (для отмены)" hint="Необязательно, например job-1">
            <UiControl v-model="operationId" mono placeholder="job-1" />
          </UiField>
        </div>

        <UiField label="Параметры (JSON-объект)">
          <UiControl v-model="paramsText" as="textarea" rows="5" mono />
        </UiField>

        <UiInline :gap="2" wrap>
          <UiButton
            type="submit"
            appearance="solid"
            tone="accent"
            :busy="running"
            :disabled="!selectedMethod"
          >
            <AppIcon name="send" />
            <span>Вызвать</span>
          </UiButton>
          <UiButton v-if="running && activeOperation" tone="danger" @click="handleCancel">
            Отменить ({{ activeOperation }})
          </UiButton>
        </UiInline>
      </form>
    </UiCard>

    <UiMessage v-if="error" tone="danger">{{ error }}</UiMessage>

    <UiCard v-if="result !== undefined">
      <UiInline justify="between">
        <UiHeading as="h2" size="sm">Результат</UiHeading>
        <UiBadge v-if="elapsedMs !== null" mono>{{ elapsedMs }} мс</UiBadge>
      </UiInline>
      <UiJsonView :value="result" />
    </UiCard>
  </section>
</template>

<style scoped>
.panel-stack {
  display: grid;
  gap: var(--sp-4);
}
.service-form {
  display: grid;
  gap: var(--sp-3);
}
.row-two {
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: var(--sp-3);
}
@media (max-width: 680px) {
  .row-two {
    grid-template-columns: 1fr;
  }
}
</style>
