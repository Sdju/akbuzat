<script setup lang="ts">
import { ref, watch } from "vue";
import {
  AkbuzatRpcError,
  describeRpcError,
  type PeerInvitation,
} from "@akbuzat/core/modules/protocol/index.ts";
import { callRemoteRpc } from "../remote-transport/index.ts";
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

const props = defineProps<{
  peer: PeerInvitation;
  privateKey: Uint8Array;
}>();

const methods = ref<string[]>([]);
const selected = ref("");
const paramsText = ref('{\n  "value": "hello"\n}');
const loadingList = ref(false);
const calling = ref(false);
const error = ref("");
const output = ref<unknown>(undefined);

function formatErr(err: unknown): string {
  if (err instanceof AkbuzatRpcError) return describeRpcError(err.code, err.message);
  return err instanceof Error ? err.message : String(err);
}

async function refresh() {
  loadingList.value = true;
  error.value = "";
  try {
    methods.value = await callRemoteRpc<string[]>(props.peer, props.privateKey, "services.list");
    if (!selected.value && methods.value.length) selected.value = methods.value[0]!;
  } catch (err) {
    error.value = formatErr(err);
  } finally {
    loadingList.value = false;
  }
}

async function invoke() {
  if (!selected.value) return;
  error.value = "";
  output.value = undefined;
  let params: Record<string, unknown>;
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

  calling.value = true;
  try {
    output.value = await callRemoteRpc(props.peer, props.privateKey, "services.call", {
      method: selected.value,
      params,
    });
  } catch (err) {
    error.value = formatErr(err);
  } finally {
    calling.value = false;
  }
}

watch(
  () => props.peer.route,
  () => {
    selected.value = "";
    output.value = undefined;
    void refresh();
  },
  { immediate: true },
);
</script>

<template>
  <UiCard>
    <UiInline justify="between" wrap>
      <UiHeading as="h2" size="sm">Разрешённые сервисы</UiHeading>
      <UiButton size="sm" :busy="loadingList" @click="refresh">
        <AppIcon name="refresh-cw" />
        <span>Обновить</span>
      </UiButton>
    </UiInline>

    <UiHint v-if="!methods.length && !loadingList">Нет доступных сервисных методов.</UiHint>

    <form v-else class="svc-form" @submit.prevent="invoke">
      <UiField label="Метод">
        <UiControl v-model="selected" as="select" mono>
          <option v-for="m in methods" :key="m" :value="m">{{ m }}</option>
        </UiControl>
      </UiField>
      <UiField label="Параметры (JSON)">
        <UiControl v-model="paramsText" as="textarea" rows="3" mono />
      </UiField>
      <div>
        <UiButton type="submit" size="sm" appearance="solid" tone="accent" :busy="calling">
          <AppIcon name="send" />
          <span>Вызвать через Hub</span>
        </UiButton>
      </div>
    </form>

    <UiMessage v-if="error" tone="danger">{{ error }}</UiMessage>
    <UiJsonView v-if="output !== undefined" :value="output" />
  </UiCard>
</template>

<style scoped>
.svc-form {
  display: grid;
  gap: var(--sp-2);
}
</style>
