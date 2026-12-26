<script setup lang="ts">
import { computed, onBeforeUnmount, ref } from "vue";
import {
  AkbuzatRpcError,
  describeRpcError,
  type AkbuzatEvent,
} from "@akbuzat/core/modules/protocol/index.ts";
import { formatTime, prettyJson } from "../../common/format.ts";
import {
  emitEvent,
  subscribeOperatorEvents,
  type OperatorEventSubscription,
} from "../operator-api/index.ts";
import { UiBadge } from "../ui/UiBadge/index.ts";
import { UiButton } from "../ui/UiButton/index.ts";
import { UiCard } from "../ui/UiCard/index.ts";
import { UiControl } from "../ui/UiControl/index.ts";
import { UiField } from "../ui/UiField/index.ts";
import { UiHeading } from "../ui/UiHeading/index.ts";
import { UiHint } from "../ui/UiHint/index.ts";
import { UiInline } from "../ui/UiInline/index.ts";
import { UiMessage } from "../ui/UiMessage/index.ts";
import { UiStatusDot } from "../ui/UiStatusDot/index.ts";
import { AppIcon } from "../ui/icons/index.ts";

interface LoggedEvent {
  seq: number;
  at: number;
  event: AkbuzatEvent;
}

const topicsInput = ref("demo.done");
const subscribedTopics = ref<string[]>([]);
const connected = ref(false);
const feed = ref<LoggedEvent[]>([]);
const feedFilter = ref("");
const emitTopic = ref("demo.done");
const emitPayload = ref('{\n  "ok": true\n}');
const emitting = ref(false);
const error = ref("");
const info = ref("");

let subscription: OperatorEventSubscription | null = null;
let infoTimer: ReturnType<typeof setTimeout> | undefined;
let seq = 1;

const payloadValidation = computed(() => {
  const raw = emitPayload.value.trim();
  if (!raw) return { ok: true as const, value: null as unknown };
  try {
    return { ok: true as const, value: JSON.parse(raw) as unknown };
  } catch {
    return { ok: false as const, message: "Синтаксическая ошибка JSON" };
  }
});

const filteredFeed = computed(() => {
  const q = feedFilter.value.trim().toLowerCase();
  if (!q) return feed.value;
  return feed.value.filter(
    (item) =>
      item.event.topic.toLowerCase().includes(q) ||
      (item.event.source ?? "@operator").toLowerCase().includes(q),
  );
});

function formatErr(err: unknown): string {
  if (err instanceof AkbuzatRpcError) return describeRpcError(err.code, err.message);
  return err instanceof Error ? err.message : String(err);
}

function showInfo(text: string) {
  info.value = text;
  if (infoTimer) clearTimeout(infoTimer);
  infoTimer = setTimeout(() => {
    info.value = "";
  }, 3500);
}

function disconnect() {
  subscription?.close();
  subscription = null;
  connected.value = false;
  subscribedTopics.value = [];
}

function connect() {
  disconnect();
  error.value = "";
  const topics = topicsInput.value
    .split(",")
    .map((s) => s.trim())
    .filter(Boolean);
  if (!topics.length) {
    error.value = "Укажите хотя бы одну тему подписки";
    return;
  }
  subscription = subscribeOperatorEvents(topics, {
    onReady(active) {
      connected.value = true;
      subscribedTopics.value = active;
      error.value = "";
    },
    onMessage(event) {
      feed.value.unshift({ seq: seq++, at: Date.now(), event });
      if (feed.value.length > 100) feed.value.length = 100;
    },
    onError(message) {
      connected.value = false;
      error.value = message;
    },
  });
}

function formatPayload() {
  if (!payloadValidation.value.ok) return;
  emitPayload.value = JSON.stringify(payloadValidation.value.value, null, 2);
}

async function handleEmit() {
  error.value = "";
  const topic = emitTopic.value.trim();
  if (!topic) {
    error.value = "Укажите тему события";
    return;
  }
  if (!payloadValidation.value.ok) {
    error.value = payloadValidation.value.message;
    return;
  }
  emitting.value = true;
  try {
    await emitEvent(topic, payloadValidation.value.value);
    showInfo(`Событие «${topic}» отправлено`);
  } catch (err) {
    error.value = formatErr(err);
  } finally {
    emitting.value = false;
  }
}

onBeforeUnmount(() => {
  disconnect();
  if (infoTimer) clearTimeout(infoTimer);
});
</script>

<template>
  <section class="panel-stack">
    <div>
      <UiHeading as="h1" size="lg">События</UiHeading>
      <UiHint>
        Потоковая подписка на события демона по WebSocket (<code>/api/v1/rpc</code>) и публикация
        операторских событий.
      </UiHint>
    </div>

    <UiMessage v-if="error" tone="danger">{{ error }}</UiMessage>
    <UiMessage v-if="info" tone="success">{{ info }}</UiMessage>

    <div class="two-cols">
      <UiCard>
        <UiInline justify="between" wrap>
          <UiHeading as="h2" size="sm">Подписка</UiHeading>
          <UiBadge :tone="connected ? 'success' : 'neutral'">
            <UiStatusDot :tone="connected ? 'success' : 'muted'" :size="6" />
            <span>{{ connected ? "Подключено" : "Отключено" }}</span>
          </UiBadge>
        </UiInline>

        <form class="card-form" @submit.prevent="connect">
          <UiField
            v-slot="{ control }"
            label="Темы через запятую"
            hint="История не хранится, очередь демона — 128 сообщений"
          >
            <UiControl
              v-bind="control"
              v-model="topicsInput"
              mono
              placeholder="demo.done, build.finished"
            />
          </UiField>
          <UiInline :gap="2" wrap>
            <UiButton type="submit" appearance="solid" tone="accent" size="sm">
              <AppIcon name="radio" />
              <span>{{ connected ? "Переподключить" : "Подписаться" }}</span>
            </UiButton>
            <UiButton v-if="connected" size="sm" tone="danger" @click="disconnect">
              Отключиться
            </UiButton>
          </UiInline>
        </form>

        <UiInline v-if="subscribedTopics.length" :gap="1" wrap>
          <UiBadge v-for="t in subscribedTopics" :key="t" tone="info" mono>{{ t }}</UiBadge>
        </UiInline>
      </UiCard>

      <UiCard>
        <UiHeading as="h2" size="sm">Опубликовать событие</UiHeading>
        <form class="card-form" @submit.prevent="handleEmit">
          <UiField v-slot="{ control }" label="Тема" required>
            <UiControl v-bind="control" v-model="emitTopic" mono placeholder="demo.done" />
          </UiField>
          <UiField
            v-slot="{ control }"
            label="Данные (JSON)"
            :error="payloadValidation.ok ? undefined : payloadValidation.message"
          >
            <UiControl v-bind="control" v-model="emitPayload" as="textarea" rows="3" mono />
          </UiField>
          <UiInline justify="between" wrap>
            <UiButton
              type="submit"
              size="sm"
              appearance="solid"
              tone="accent"
              :busy="emitting"
              :disabled="!emitTopic.trim() || !payloadValidation.ok"
            >
              <AppIcon name="send" />
              <span>Отправить</span>
            </UiButton>
            <UiButton
              size="sm"
              appearance="quiet"
              :disabled="!payloadValidation.ok"
              @click="formatPayload"
            >
              <AppIcon name="code-2" />
              <span>Форматировать</span>
            </UiButton>
          </UiInline>
        </form>
      </UiCard>
    </div>

    <UiCard>
      <UiInline justify="between" wrap>
        <UiInline :gap="2">
          <UiHeading as="h2" size="sm">Лента событий</UiHeading>
          <UiBadge mono>{{ filteredFeed.length }} / {{ feed.length }}</UiBadge>
        </UiInline>
        <UiInline :gap="2" wrap>
          <div v-if="feed.length" class="filter-box">
            <UiControl v-model="feedFilter" mono placeholder="Фильтр по теме…" />
          </div>
          <UiButton v-if="feed.length" size="sm" appearance="quiet" @click="feed = []">
            Очистить
          </UiButton>
        </UiInline>
      </UiInline>

      <UiHint v-if="!feed.length">
        Пока нет принятых событий. Подпишитесь на тему слева и отправьте тестовое событие справа.
      </UiHint>
      <UiHint v-else-if="!filteredFeed.length">Нет событий по фильтру «{{ feedFilter }}».</UiHint>
      <div v-else class="event-list">
        <div v-for="item in filteredFeed" :key="item.seq" class="event-row">
          <UiInline justify="between" wrap>
            <UiInline :gap="2" wrap>
              <UiBadge tone="accent" mono>{{ item.event.topic }}</UiBadge>
              <UiBadge mono>{{ item.event.source ?? "@operator" }}</UiBadge>
            </UiInline>
            <span class="event-time">{{ formatTime(item.at) }}</span>
          </UiInline>
          <pre class="event-data"><code>{{ prettyJson(item.event.data) }}</code></pre>
        </div>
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
.two-cols {
  display: grid;
  grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
  gap: var(--sp-3);
  align-items: start;
}
.card-form {
  display: grid;
  gap: var(--sp-3);
}
.filter-box {
  width: 210px;
}
.event-list {
  display: grid;
  gap: var(--sp-2);
  min-width: 0;
}
.event-row {
  display: grid;
  gap: var(--sp-2);
  min-width: 0;
  padding: var(--sp-2) var(--sp-3);
  border: 1px solid var(--line);
  border-radius: var(--r-md);
  background: var(--bg-sunken);
}
.event-time {
  color: var(--muted);
  font-family: var(--mono);
  font-size: var(--fs-2xs);
}
.event-data {
  margin: 0;
  font-family: var(--mono);
  font-size: var(--fs-xs);
  color: var(--text-2);
  overflow-x: auto;
}
@media (max-width: 820px) {
  .two-cols {
    grid-template-columns: 1fr;
  }
  .filter-box {
    width: 100%;
  }
}
</style>
