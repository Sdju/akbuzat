<script setup lang="ts">
import { onMounted, ref } from "vue";
import type { ApiSchemaResponse } from "@akbuzat/core/modules/protocol/index.ts";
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

const schema = ref<ApiSchemaResponse | null>(null);
const method = ref("self.get");
const paramsText = ref("{}");
const running = ref(false);
const error = ref("");
const output = ref<unknown>(undefined);

async function loadSchema() {
  try {
    schema.value = await fetchApiSchema();
    error.value = "";
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err);
  }
}

function selectMethod(name: string) {
  method.value = name;
  paramsText.value = "{}";
}

async function execute() {
  error.value = "";
  output.value = undefined;
  let params: Record<string, unknown> = {};
  try {
    const parsed = JSON.parse(paramsText.value.trim() || "{}");
    if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) {
      throw new Error("Параметры должны быть JSON-объектом");
    }
    params = parsed as Record<string, unknown>;
  } catch (err) {
    error.value = err instanceof Error ? err.message : "Некорректный JSON";
    return;
  }

  running.value = true;
  try {
    output.value = await callOperatorRpc(method.value.trim(), params);
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err);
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
        <UiHeading as="h1" size="lg">RPC-консоль и схема API v1</UiHeading>
        <UiHint
          >Просмотр методов демона (api.schema) и выполнение произвольных JSON-RPC вызовов.</UiHint
        >
      </div>
      <UiButton size="sm" @click="loadSchema">
        <AppIcon name="refresh-cw" />
        <span>Обновить схему</span>
      </UiButton>
    </UiInline>

    <UiCard>
      <form class="rpc-form" @submit.prevent="execute">
        <UiField label="Метод JSON-RPC" required>
          <UiControl v-model="method" mono placeholder="apps.list" />
        </UiField>
        <UiField label="Параметры (JSON-объект)">
          <UiControl v-model="paramsText" as="textarea" rows="4" mono />
        </UiField>
        <div>
          <UiButton type="submit" appearance="solid" tone="accent" :busy="running">
            <AppIcon name="terminal" />
            <span>Выполнить</span>
          </UiButton>
        </div>
      </form>
    </UiCard>

    <UiMessage v-if="error" tone="danger">{{ error }}</UiMessage>
    <UiCard v-if="output !== undefined">
      <UiHeading as="h2" size="sm">Ответ</UiHeading>
      <UiJsonView :value="output" />
    </UiCard>

    <UiCard v-if="schema">
      <UiInline justify="between">
        <UiHeading as="h2" size="sm">Методы API v{{ schema.version }}</UiHeading>
        <UiBadge mono>{{ schema.methods.length }}</UiBadge>
      </UiInline>
      <div class="methods-grid">
        <button
          v-for="item in schema.methods"
          :key="item.method"
          type="button"
          class="method-item"
          :class="{ active: method === item.method }"
          @click="selectMethod(item.method)"
        >
          <span class="method-name">{{ item.method }}</span>
          <span class="method-params">{{ item.params || "—" }}</span>
        </button>
      </div>
    </UiCard>
  </section>
</template>

<style scoped>
.panel-stack {
  display: grid;
  gap: var(--sp-4);
}
.rpc-form {
  display: grid;
  gap: var(--sp-3);
}
.methods-grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(220px, 1fr));
  gap: var(--sp-2);
}
.method-item {
  display: grid;
  gap: 2px;
  text-align: left;
  padding: var(--sp-2) var(--sp-3);
  border: 1px solid var(--line);
  border-radius: var(--r-md);
  background: var(--bg-sunken);
  transition: border-color var(--t-fast);
}
.method-item:hover,
.method-item.active {
  border-color: var(--accent);
}
.method-name {
  font-family: var(--mono);
  font-size: var(--fs-xs);
  color: var(--text);
}
.method-params {
  font-family: var(--mono);
  font-size: var(--fs-2xs);
  color: var(--muted);
}
</style>
