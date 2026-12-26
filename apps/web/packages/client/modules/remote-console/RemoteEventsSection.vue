<script setup lang="ts">
import { onBeforeUnmount, ref, watch } from "vue";
import {
  AkbuzatRpcError,
  describeRpcError,
  type AkbuzatEvent,
  type PeerInvitation,
} from "@akbuzat/core/modules/protocol/index.ts";
import { formatTime, prettyJson } from "../../common/format.ts";
import { subscribeRemoteEvents, type RemoteSubscriptionHandle } from "../remote-transport/index.ts";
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

const props = defineProps<{
  peer: PeerInvitation;
  privateKey: Uint8Array;
}>();

const topic = ref("demo.done");
const source = ref("@operator");
const subscribed = ref(false);
const connecting = ref(false);
const error = ref("");
const items = ref<Array<{ seq: number; at: number; event: AkbuzatEvent }>>([]);
let handle: RemoteSubscriptionHandle | null = null;
let seq = 1;

function stop() {
  handle?.close();
  handle = null;
  subscribed.value = false;
}

async function start() {
  stop();
  error.value = "";
  const cleanTopic = topic.value.trim();
  const cleanSource = source.value.trim() || "@operator";
  if (!cleanTopic) {
    error.value = "Укажите тему события";
    return;
  }
  connecting.value = true;
  try {
    handle = await subscribeRemoteEvents(
      props.peer,
      props.privateKey,
      { topic: cleanTopic, source: cleanSource },
      {
        onEvent(event) {
          items.value.unshift({ seq: seq++, at: Date.now(), event });
          if (items.value.length > 50) items.value.length = 50;
        },
        onClose(reason) {
          subscribed.value = false;
          if (reason) error.value = `Подписка завершена: ${reason}`;
        },
      },
    );
    subscribed.value = true;
  } catch (err) {
    error.value =
      err instanceof AkbuzatRpcError
        ? describeRpcError(err.code, err.message)
        : err instanceof Error
          ? err.message
          : String(err);
  } finally {
    connecting.value = false;
  }
}

watch(
  () => props.peer.route,
  () => {
    stop();
    items.value = [];
  },
);

onBeforeUnmount(stop);
</script>

<template>
  <UiCard>
    <UiInline justify="between" wrap>
      <UiHeading as="h2" size="sm">Подписка на события (E2EE)</UiHeading>
      <UiInline :gap="1">
        <UiStatusDot :tone="subscribed ? 'success' : 'muted'" />
        <UiHint as="span">{{ subscribed ? "Активна" : "Отключена" }}</UiHint>
      </UiInline>
    </UiInline>

    <div class="sub-grid">
      <UiField label="Тема">
        <UiControl v-model="topic" mono placeholder="demo.done" />
      </UiField>
      <UiField label="Источник">
        <UiControl v-model="source" mono placeholder="@operator" />
      </UiField>
    </div>

    <UiInline :gap="2" wrap>
      <UiButton size="sm" appearance="solid" tone="accent" :busy="connecting" @click="start">
        <AppIcon name="radio" />
        <span>{{ subscribed ? "Переподключить" : "Подписаться" }}</span>
      </UiButton>
      <UiButton v-if="subscribed" size="sm" tone="danger" @click="stop">Остановить</UiButton>
    </UiInline>

    <UiMessage v-if="error" tone="danger">{{ error }}</UiMessage>

    <div v-if="items.length" class="events-list">
      <div v-for="entry in items" :key="entry.seq" class="event-item">
        <UiInline justify="between">
          <UiBadge tone="accent" mono>{{ entry.event.topic }}</UiBadge>
          <span class="time">{{ formatTime(entry.at) }}</span>
        </UiInline>
        <pre class="data"><code>{{ prettyJson(entry.event.data) }}</code></pre>
      </div>
    </div>
    <UiHint v-else>Событий пока нет.</UiHint>
  </UiCard>
</template>

<style scoped>
.sub-grid {
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: var(--sp-2);
}
.events-list {
  display: grid;
  gap: var(--sp-2);
}
.event-item {
  display: grid;
  gap: 4px;
  padding: var(--sp-2);
  border: 1px solid var(--line);
  border-radius: var(--r-md);
  background: var(--bg-sunken);
}
.time {
  font-family: var(--mono);
  font-size: var(--fs-2xs);
  color: var(--muted);
}
.data {
  margin: 0;
  font-family: var(--mono);
  font-size: var(--fs-xs);
  color: var(--text-2);
  overflow-x: auto;
}
@media (max-width: 600px) {
  .sub-grid {
    grid-template-columns: 1fr;
  }
}
</style>
