<script setup lang="ts">
import { computed, onMounted, reactive, ref } from "vue";
import {
  AkbuzatRpcError,
  describeRpcError,
  type ApiSchemaResponse,
} from "@akbuzat/core/modules/protocol/index.ts";
import { copyToClipboard } from "../../common/format.ts";
import { callOperatorRpc, fetchApiSchema } from "../operator-api/index.ts";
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
import {
  buildCliCommand,
  buildParamsFromFields,
  describeMethod,
  groupOfMethod,
  METHOD_GROUPS,
  parseMethodParams,
  STREAM_ONLY_METHODS,
} from "./catalog.ts";

const schema = ref<ApiSchemaResponse | null>(null);
const loadingSchema = ref(false);
const selectedMethod = ref("self.get");
const searchQuery = ref("");
const inputMode = ref<"form" | "json">("form");
const fieldValues = reactive<Record<string, string>>({});
const rawJson = ref("{}");
const running = ref(false);
const error = ref("");
const output = ref<unknown>(undefined);
const elapsedMs = ref<number | null>(null);
const copiedCli = ref(false);

const selectedDescriptor = computed(() =>
  schema.value?.methods.find((m) => m.method === selectedMethod.value),
);

const paramSpecs = computed(() => parseMethodParams(selectedDescriptor.value?.params ?? ""));
const isStreamOnly = computed(() => STREAM_ONLY_METHODS.has(selectedMethod.value));

const groupedMethods = computed(() => {
  const all = schema.value?.methods ?? [];
  const q = searchQuery.value.trim().toLowerCase();
  const filtered = q
    ? all.filter(
        (m) =>
          m.method.toLowerCase().includes(q) ||
          describeMethod(m.method).toLowerCase().includes(q),
      )
    : all;

  return METHOD_GROUPS.map((group) => ({
    ...group,
    items: filtered.filter((m) => groupOfMethod(m.method) === group.id),
  })).filter((g) => g.items.length > 0);
});

const rawJsonValidation = computed(() => {
  const text = rawJson.value.trim();
  if (!text) return { ok: true as const, value: {} as Record<string, unknown> };
  try {
    const parsed = JSON.parse(text);
    if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) {
      return { ok: false as const, message: "Параметры должны быть JSON-объектом ({ ... })" };
    }
    return { ok: true as const, value: parsed as Record<string, unknown> };
  } catch {
    return { ok: false as const, message: "Синтаксическая ошибка JSON" };
  }
});

const resolvedParams = computed(() => {
  if (!paramSpecs.value.length) return { ok: true as const, value: {} as Record<string, unknown> };
  if (inputMode.value === "json") return rawJsonValidation.value;
  return buildParamsFromFields(paramSpecs.value, fieldValues);
});

const cliPreview = computed(() =>
  buildCliCommand(selectedMethod.value, resolvedParams.value.ok ? resolvedParams.value.value : {}),
);

function formatErr(err: unknown): string {
  if (err instanceof AkbuzatRpcError) return describeRpcError(err.code, err.message);
  return err instanceof Error ? err.message : String(err);
}

function selectMethod(name: string) {
  selectedMethod.value = name;
  inputMode.value = "form";
  error.value = "";
  output.value = undefined;
  elapsedMs.value = null;
  for (const key of Object.keys(fieldValues)) delete fieldValues[key];
  rawJson.value = "{}";
}

function switchMode(mode: "form" | "json") {
  if (mode === "json" && inputMode.value === "form") {
    const built = buildParamsFromFields(paramSpecs.value, fieldValues);
    if (built.ok) rawJson.value = JSON.stringify(built.value, null, 2);
  }
  inputMode.value = mode;
}

function formatRawJson() {
  if (!rawJsonValidation.value.ok) return;
  rawJson.value = JSON.stringify(rawJsonValidation.value.value, null, 2);
}

async function copyCli() {
  copiedCli.value = await copyToClipboard(cliPreview.value);
  setTimeout(() => {
    copiedCli.value = false;
  }, 1500);
}

async function loadSchema() {
  loadingSchema.value = true;
  try {
    schema.value = await fetchApiSchema();
    error.value = "";
  } catch (err) {
    error.value = formatErr(err);
  } finally {
    loadingSchema.value = false;
  }
}

async function execute() {
  if (isStreamOnly.value) return;
  if (!resolvedParams.value.ok) {
    error.value = resolvedParams.value.message;
    return;
  }
  error.value = "";
  output.value = undefined;
  elapsedMs.value = null;

  running.value = true;
  const started = performance.now();
  try {
    output.value = await callOperatorRpc(selectedMethod.value, resolvedParams.value.value);
    elapsedMs.value = Math.round(performance.now() - started);
  } catch (err) {
    error.value = formatErr(err);
  } finally {
    running.value = false;
  }
}

onMounted(() => void loadSchema());
</script>

<template>
  <section class="panel-stack">
    <UiInline justify="between" wrap>
      <div>
        <UiHeading as="h1" size="lg">API-песочница</UiHeading>
        <UiHint>
          Справочник методов демона и отладка интеграций: выберите метод слева, заполните поля и
          скопируйте готовую команду CLI.
        </UiHint>
      </div>
      <UiButton size="sm" :busy="loadingSchema" @click="loadSchema">
        <AppIcon name="refresh-cw" />
        <span>Обновить схему</span>
      </UiButton>
    </UiInline>

    <div class="explorer">
      <aside class="catalog" aria-label="Каталог методов API">
        <div class="catalog-search">
          <UiControl v-model="searchQuery" mono placeholder="Поиск метода…" />
        </div>

        <div v-if="groupedMethods.length" class="catalog-groups">
          <div v-for="group in groupedMethods" :key="group.id" class="catalog-group">
            <span class="group-label">{{ group.title }}</span>
            <button
              v-for="item in group.items"
              :key="item.method"
              type="button"
              class="catalog-item"
              :class="{ active: selectedMethod === item.method }"
              @click="selectMethod(item.method)"
            >
              <span class="catalog-name">{{ item.method }}</span>
              <UiBadge v-if="STREAM_ONLY_METHODS.has(item.method)" tone="info" mono>WS</UiBadge>
            </button>
          </div>
        </div>
        <UiHint v-else>Методы не найдены.</UiHint>
      </aside>

      <div class="workspace">
        <UiCard>
          <UiInline justify="between" wrap>
            <div class="method-head">
              <UiInline :gap="2" wrap>
                <code class="method-title">{{ selectedMethod }}</code>
                <UiBadge :tone="isStreamOnly ? 'info' : 'neutral'" mono>
                  {{ isStreamOnly ? "Только WS" : "HTTP / WS" }}
                </UiBadge>
              </UiInline>
              <UiHint>{{ describeMethod(selectedMethod) }}</UiHint>
            </div>

            <UiInline v-if="paramSpecs.length && !isStreamOnly" :gap="1">
              <UiButton
                size="sm"
                shape="pill"
                :active="inputMode === 'form'"
                @click="switchMode('form')"
              >
                Форма
              </UiButton>
              <UiButton
                size="sm"
                shape="pill"
                :active="inputMode === 'json'"
                @click="switchMode('json')"
              >
                JSON
              </UiButton>
            </UiInline>
          </UiInline>

          <UiMessage v-if="isStreamOnly" tone="warning">
            Потоковый метод работает только через WebSocket/STDIO — используйте раздел «События» для
            живых подписок.
          </UiMessage>

          <form v-else class="rpc-form" @submit.prevent="execute">
            <template v-if="!paramSpecs.length">
              <UiInline justify="between" wrap>
                <UiHint as="span">Метод не принимает параметров.</UiHint>
                <UiButton type="submit" appearance="solid" tone="accent" :busy="running">
                  <AppIcon name="play" />
                  <span>Выполнить</span>
                </UiButton>
              </UiInline>
            </template>

            <template v-else-if="inputMode === 'form'">
              <div class="fields-grid">
                <UiField
                  v-for="field in paramSpecs"
                  :key="field.name"
                  v-slot="{ control }"
                  :label="field.required ? field.name : `${field.name} (необязательно)`"
                  :hint="field.hint"
                  :required="field.required"
                >
                  <UiControl
                    v-bind="control"
                    v-model="fieldValues[field.name]"
                    :as="field.kind === 'json' ? 'textarea' : 'input'"
                    :type="field.kind === 'number' ? 'number' : 'text'"
                    :rows="field.kind === 'json' ? 3 : undefined"
                    mono
                    :placeholder="field.placeholder"
                  />
                </UiField>
              </div>

              <div>
                <UiButton type="submit" appearance="solid" tone="accent" :busy="running">
                  <AppIcon name="play" />
                  <span>Выполнить</span>
                </UiButton>
              </div>
            </template>

            <template v-else>
              <UiField
                v-slot="{ control }"
                label="Параметры (JSON-объект)"
                :error="rawJsonValidation.ok ? undefined : rawJsonValidation.message"
              >
                <UiControl v-bind="control" v-model="rawJson" as="textarea" rows="5" mono />
              </UiField>

              <UiInline justify="between" wrap>
                <UiButton
                  type="submit"
                  appearance="solid"
                  tone="accent"
                  :busy="running"
                  :disabled="!rawJsonValidation.ok"
                >
                  <AppIcon name="play" />
                  <span>Выполнить</span>
                </UiButton>
                <UiButton
                  size="sm"
                  appearance="quiet"
                  :disabled="!rawJsonValidation.ok"
                  @click="formatRawJson"
                >
                  <AppIcon name="code-2" />
                  <span>Форматировать</span>
                </UiButton>
              </UiInline>
            </template>
          </form>

          <div v-if="!isStreamOnly" class="cli-box">
            <span class="cli-label">CLI</span>
            <code class="cli-code">{{ cliPreview }}</code>
            <UiButton size="sm" appearance="quiet" @click="copyCli">
              <AppIcon :name="copiedCli ? 'check' : 'copy'" />
              <span>{{ copiedCli ? "Скопировано" : "Копировать" }}</span>
            </UiButton>
          </div>
        </UiCard>

        <UiMessage v-if="error" tone="danger">{{ error }}</UiMessage>

        <UiCard v-if="output !== undefined">
          <UiInline justify="between" wrap>
            <UiHeading as="h2" size="sm">Ответ</UiHeading>
            <UiBadge v-if="elapsedMs !== null" tone="success" mono>
              <AppIcon name="clock" />
              <span>{{ elapsedMs }} мс</span>
            </UiBadge>
          </UiInline>
          <UiJsonView :value="output" />
        </UiCard>
      </div>
    </div>
  </section>
</template>

<style scoped>
.panel-stack {
  display: grid;
  gap: var(--sp-4);
  min-width: 0;
}
.explorer {
  display: grid;
  grid-template-columns: 260px minmax(0, 1fr);
  gap: var(--sp-4);
  align-items: start;
  min-width: 0;
}
.catalog {
  display: grid;
  gap: var(--sp-3);
  padding: var(--sp-3);
  border: 1px solid var(--line);
  border-radius: var(--r-lg);
  background: var(--bg-2);
  min-width: 0;
}
.catalog-groups {
  display: grid;
  gap: var(--sp-3);
  max-height: 540px;
  overflow-y: auto;
  padding-right: 2px;
}
.catalog-group {
  display: grid;
  gap: 2px;
}
.group-label {
  padding: 2px var(--sp-2) 4px;
  color: var(--faint);
  font-size: var(--fs-2xs);
  letter-spacing: var(--track-label);
  text-transform: uppercase;
}
.catalog-item {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--sp-2);
  padding: 6px var(--sp-2);
  border-radius: var(--r-sm);
  border: 1px solid transparent;
  text-align: left;
  color: var(--text-2);
  transition:
    background var(--t-fast),
    border-color var(--t-fast),
    color var(--t-fast);
}
.catalog-item:hover {
  background: var(--hover);
  color: var(--text);
}
.catalog-item.active {
  background: var(--active);
  border-color: var(--accent);
  color: var(--text);
}
.catalog-name {
  font-family: var(--mono);
  font-size: var(--fs-xs);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.workspace {
  display: grid;
  gap: var(--sp-3);
  min-width: 0;
}
.method-head {
  display: grid;
  gap: 4px;
  min-width: 0;
}
.method-title {
  font-family: var(--mono);
  font-size: var(--fs-md);
  font-weight: 600;
  color: var(--text);
}
.rpc-form {
  display: grid;
  gap: var(--sp-3);
  padding-top: var(--sp-2);
  border-top: 1px solid var(--line);
}
.fields-grid {
  display: grid;
  gap: var(--sp-3);
}
.cli-box {
  display: flex;
  align-items: center;
  gap: var(--sp-2);
  padding: var(--sp-2) var(--sp-3);
  border: 1px solid var(--line);
  border-radius: var(--r-md);
  background: var(--bg-sunken);
  min-width: 0;
}
.cli-label {
  color: var(--faint);
  font-family: var(--mono);
  font-size: var(--fs-2xs);
  letter-spacing: var(--track-label);
}
.cli-code {
  flex: 1;
  font-family: var(--mono);
  font-size: var(--fs-2xs);
  color: var(--muted);
  overflow-x: auto;
  white-space: nowrap;
}
@media (max-width: 900px) {
  .explorer {
    grid-template-columns: 1fr;
  }
  .catalog-groups {
    max-height: 240px;
  }
}
</style>
