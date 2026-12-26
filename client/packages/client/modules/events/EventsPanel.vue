<script setup lang="ts">
import { onBeforeUnmount, ref } from "vue";
import type { AkbuzatEvent } from "@akbuzat/core/modules/protocol/index.ts";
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
const emitTopic = ref("demo.done");
const emitPayload = ref('{\n  "ok": true\n}');
const emitting = ref(false);
const error = ref("");
const info = ref("");

let subscription: OperatorEventSubscription | null = null;
let seq = 1;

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

async function handleEmit() {
  error.value = "";
  info.value = "";
  const topic = emitTopic.value.trim();
  if (!topic) {
    error.value = "Укажите тему события";
    return;
  }
  let data: unknown = null;
  if (emitPayload.value.trim()) {
    try {
      data = JSON.parse(emitPayload.value);
    } catch {
      error.value = "Некорректный JSON в данных события";
      return;
    }
  }
  emitting.value = true;
  try {
    await emitEvent(topic, data);
    info.value = `Событие «${topic}» отправлено`;
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err);
  } finally {
    emitting.value = false;
  }
}

onBeforeUnmount(disconnect);
</script>

<template>
  <section class="panel-stack">
    <div>
      <UiHeading as="h1" size="lg">События</UiHeading>
      <UiHint
        >Потоковая подписка на события демона напрямую по WebSocket (/api/v1/rpc) и публикация
        операторских событий.</UiHint
      >
    </div>

    <UiMessage v-if="error" tone="danger">{{ error }}</UiMessage>
    <UiMessage v-if="info" tone="success">{{ info }}</UiMessage>

    <div class="two-cols">
      <UiCard>
        <UiInline justify="between">
          <UiHeading as="h2" size="sm">Подписка</UiHeading>
          <UiInline :gap="1">
            <UiStatusDot :tone="connected ? 'success' : 'muted'" />
            <UiHint as="span">{{ connected ? "Подключено" : "Отключено" }}</UiHint>
          </UiInline>
        </UiInline>
        <UiField
          label="Темы через запятую"
          hint="История не хранится, очередь демона — 128 сообщений"
        >
          <UiControl v-model="topicsInput" mono placeholder="demo.done, build.finished" />
        </UiField>
        <UiInline :gap="2" wrap>
          <UiButton appearance="solid" tone="accent" size="sm" @click="connect">
            <AppIcon name="radio" />
            <span>{{ connected ? "Переподключить" : "Подписаться" }}</span>
          </UiButton>
          <UiButton v-if="connected" size="sm" tone="danger" @click="disconnect"
            >Отключиться</UiButton
          >
          <UiButton v-if="feed.length" size="sm" appearance="quiet" @click="feed = []"
            >Очистить</UiButton
          >
        </UiInline>
        <UiInline v-if="subscribedTopics.length" :gap="1" wrap>
          <UiBadge v-for="t in subscribedTopics" :key="t" tone="info" mono>{{ t }}</UiBadge>
        </UiInline>
      </UiCard>

      <UiCard>
        <UiHeading as="h2" size="sm">Опубликовать событие</UiHeading>
        <form class="emit-form" @submit.prevent="handleEmit">
          <UiField label="Тема" required>
            <UiControl v-model="emitTopic" mono placeholder="demo.done" />
          </UiField>
          <UiField label="Данные (JSON)">
            <UiControl v-model="emitPayload" as="textarea" rows="3" mono />
          </UiField>
          <div>
            <UiButton type="submit" size="sm" :busy="emitting">
              <AppIcon name="send" />
              <span>Отправить</span>
            </UiButton>
          </div>
        </form>
      </UiCard>
    </div>

    <UiCard>
      <UiHeading as="h2" size="sm">Лента событий ({{ feed.length }})</UiHeading>
      <UiHint v-if="!feed.length">Пока нет принятых событий.</UiHint>
      <div v-else class="event-list">
        <div v-for="item in feed" :key="item.seq" class="event-row">
          <UiInline justify="between" wrap>
            <UiInline :gap="2">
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
}
.two-cols {
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: var(--sp-3);
}
.emit-form {
  display: grid;
  gap: var(--sp-2);
}
.event-list {
  display: grid;
  gap: var(--sp-2);
}
.event-row {
  display: grid;
  gap: var(--sp-2);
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
}
</style>
