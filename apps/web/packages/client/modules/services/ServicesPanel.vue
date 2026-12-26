<script setup lang="ts">
import { computed, onMounted, ref } from "vue";
import { AkbuzatRpcError, describeRpcError } from "@akbuzat/core/modules/protocol/index.ts";
import { formatTime } from "../../common/format.ts";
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
import { UiSpinner } from "../ui/UiSpinner/index.ts";
import { AppIcon } from "../ui/icons/index.ts";

interface CallHistoryItem {
  id: number;
  at: number;
  method: string;
  paramsText: string;
  ok: boolean;
  elapsedMs: number;
}

const methods = ref<string[]>([]);
const loadingMethods = ref(true);
const selectedMethod = ref("");
const paramsText = ref('{\n  "value": "hello"\n}');
const operationId = ref("");
const running = ref(false);
const activeOperation = ref<string | null>(null);
const error = ref("");
const result = ref<unknown>(undefined);
const elapsedMs = ref<number | null>(null);
const history = ref<CallHistoryItem[]>([]);
let histSeq = 1;

const jsonValidation = computed(() => {
  const raw = paramsText.value.trim();
  if (!raw) return { ok: true as const, value: {} as Record<string, unknown> };
  try {
    const parsed = JSON.parse(raw);
    if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) {
      return { ok: false as const, message: "Ожидается JSON-объект ({ ... })" };
    }
    return { ok: true as const, value: parsed as Record<string, unknown> };
  } catch {
    return { ok: false as const, message: "Синтаксическая ошибка JSON" };
  }
});

function formatErr(err: unknown): string {
  if (err instanceof AkbuzatRpcError) return describeRpcError(err.code, err.message);
  return err instanceof Error ? err.message : String(err);
}

async function loadMethods() {
  loadingMethods.value = true;
  try {
    methods.value = await listServices();
    if (!selectedMethod.value && methods.value.length) {
      selectedMethod.value = methods.value[0]!;
    }
    error.value = "";
  } catch (err) {
    error.value = formatErr(err);
  } finally {
    loadingMethods.value = false;
  }
}

function formatParams() {
  if (!jsonValidation.value.ok) return;
  paramsText.value = JSON.stringify(jsonValidation.value.value, null, 2);
}

function generateOperationId() {
  operationId.value = `op-${Math.random().toString(36).slice(2, 6)}`;
}

function restoreFromHistory(item: CallHistoryItem) {
  selectedMethod.value = item.method;
  paramsText.value = item.paramsText;
}

async function runCall() {
  if (!selectedMethod.value || !jsonValidation.value.ok) return;
  error.value = "";
  result.value = undefined;
  elapsedMs.value = null;

  const op = operationId.value.trim() || undefined;
  running.value = true;
  activeOperation.value = op ?? null;
  const started = performance.now();
  const snapshotParams = paramsText.value;
  const targetMethod = selectedMethod.value;

  try {
    result.value = await callService(targetMethod, jsonValidation.value.value, op);
    const ms = Math.round(performance.now() - started);
    elapsedMs.value = ms;
    history.value.unshift({
      id: histSeq++,
      at: Date.now(),
      method: targetMethod,
      paramsText: snapshotParams,
      ok: true,
      elapsedMs: ms,
    });
    if (history.value.length > 6) history.value.length = 6;
  } catch (err) {
    const ms = Math.round(performance.now() - started);
    error.value = formatErr(err);
    history.value.unshift({
      id: histSeq++,
      at: Date.now(),
      method: targetMethod,
      paramsText: snapshotParams,
      ok: false,
      elapsedMs: ms,
    });
    if (history.value.length > 6) history.value.length = 6;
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
    error.value = formatErr(err);
  }
}

onMounted(() => void loadMethods());
</script>

<template>
  <section class="panel-stack">
    <UiInline justify="between" wrap>
      <div>
        <UiHeading as="h1" size="lg">Сервисы</UiHeading>
        <UiHint>
          Вызов зарегистрированных STDIO и HTTP сервисов из <code>akbuzat.toml</code> через
          JSON-RPC.
        </UiHint>
      </div>
      <UiButton size="sm" :busy="loadingMethods" @click="loadMethods">
        <AppIcon name="refresh-cw" />
        <span>Обновить методы</span>
      </UiButton>
    </UiInline>

    <UiSpinner v-if="loadingMethods && !methods.length" label="Загрузка списка сервисов…" />

    <UiCard v-else-if="!methods.length">
      <UiHint>
        Нет доступных сервисных методов. Добавьте секцию <code>[services.*]</code> в
        <code>akbuzat.toml</code> и перезапустите демон.
      </UiHint>
    </UiCard>

    <UiCard v-else>
      <form class="service-form" @submit.prevent="runCall">
        <div class="row-two">
          <UiField v-slot="{ control }" label="Метод сервиса" required>
            <UiControl v-bind="control" v-model="selectedMethod" as="select" mono>
              <option value="" disabled>Выберите метод…</option>
              <option v-for="m in methods" :key="m" :value="m">{{ m }}</option>
            </UiControl>
          </UiField>

          <UiField
            v-slot="{ control }"
            label="ID операции (для отмены)"
            hint="Необязательно; позволяет прервать долгий вызов"
          >
            <div class="input-with-btn">
              <UiControl v-bind="control" v-model="operationId" mono placeholder="op-job1" />
              <UiButton
                size="sm"
                appearance="outline"
                title="Сгенерировать ID операции"
                @click="generateOperationId"
              >
                Авто
              </UiButton>
            </div>
          </UiField>
        </div>

        <UiField
          v-slot="{ control }"
          label="Параметры (JSON-объект)"
          :error="jsonValidation.ok ? undefined : jsonValidation.message"
        >
          <UiControl v-bind="control" v-model="paramsText" as="textarea" rows="5" mono />
        </UiField>

        <UiInline justify="between" wrap>
          <UiInline :gap="2" wrap>
            <UiButton
              type="submit"
              appearance="solid"
              tone="accent"
              :busy="running"
              :disabled="!selectedMethod || !jsonValidation.ok"
            >
              <AppIcon name="send" />
              <span>Вызвать</span>
            </UiButton>
            <UiButton v-if="running && activeOperation" tone="danger" @click="handleCancel">
              <AppIcon name="x" />
              <span>Отменить ({{ activeOperation }})</span>
            </UiButton>
          </UiInline>

          <UiInline :gap="1">
            <UiButton
              size="sm"
              appearance="quiet"
              :disabled="!jsonValidation.ok"
              @click="formatParams"
            >
              <AppIcon name="code-2" />
              <span>Форматировать</span>
            </UiButton>
            <UiButton size="sm" appearance="quiet" @click="paramsText = '{}'">Очистить</UiButton>
          </UiInline>
        </UiInline>
      </form>
    </UiCard>

    <UiMessage v-if="error" tone="danger">{{ error }}</UiMessage>

    <UiCard v-if="result !== undefined">
      <UiInline justify="between" wrap>
        <UiHeading as="h2" size="sm">Результат</UiHeading>
        <UiBadge v-if="elapsedMs !== null" tone="success" mono>
          <AppIcon name="clock" />
          <span>{{ elapsedMs }} мс</span>
        </UiBadge>
      </UiInline>
      <UiJsonView :value="result" />
    </UiCard>

    <UiCard v-if="history.length" density="compact">
      <UiInline justify="between">
        <UiHeading as="h2" size="sm">История вызовов сессии</UiHeading>
        <UiButton size="sm" appearance="quiet" @click="history = []">Очистить</UiButton>
      </UiInline>
      <div class="history-list">
        <button
          v-for="item in history"
          :key="item.id"
          type="button"
          class="history-row"
          title="Подставить метод и параметры в форму"
          @click="restoreFromHistory(item)"
        >
          <UiInline :gap="2" wrap>
            <UiBadge :tone="item.ok ? 'success' : 'danger'">
              {{ item.ok ? "OK" : "ERR" }}
            </UiBadge>
            <span class="history-method">{{ item.method }}</span>
          </UiInline>
          <span class="history-meta">{{ item.elapsedMs }} мс · {{ formatTime(item.at) }}</span>
        </button>
      </div>
    </UiCard>
  </section>
</template>

<style scoped>
.panel-stack {
  display: grid;
  gap: var(--sp-4);
  min-width: 0;
}
.service-form {
  display: grid;
  gap: var(--sp-3);
}
.row-two {
  display: grid;
  grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
  gap: var(--sp-3);
  align-items: start;
}
.input-with-btn {
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto;
  gap: var(--sp-2);
  align-items: center;
}
.history-list {
  display: grid;
  gap: var(--sp-1);
}
.history-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--sp-2);
  padding: var(--sp-2) var(--sp-3);
  border: 1px solid var(--line);
  border-radius: var(--r-md);
  background: var(--bg-sunken);
  text-align: left;
  flex-wrap: wrap;
  transition: border-color var(--t-fast);
}
.history-row:hover {
  border-color: var(--line-strong);
}
.history-method {
  font-family: var(--mono);
  font-size: var(--fs-xs);
  color: var(--text);
}
.history-meta {
  font-family: var(--mono);
  font-size: var(--fs-2xs);
  color: var(--muted);
}
@media (max-width: 680px) {
  .row-two {
    grid-template-columns: 1fr;
  }
}
</style>
