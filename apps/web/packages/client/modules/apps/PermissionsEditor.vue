<script setup lang="ts">
import { computed, ref, onMounted } from "vue";
import { AkbuzatRpcError } from "@akbuzat/core/modules/protocol/index.ts";
import { listPairedClients, savePermissions, type AppPermissions } from "../operator-api/index.ts";
import { UiInline } from "../ui/UiInline/index.ts";
import { UiBadge } from "../ui/UiBadge/index.ts";
import { UiHint } from "../ui/UiHint/index.ts";
import { UiButton } from "../ui/UiButton/index.ts";
import { UiMessage } from "../ui/UiMessage/index.ts";
import { UiJsonView } from "../ui/UiJsonView/index.ts";

const props = defineProps<{ row: AppPermissions; targets: string[] }>();
const emit = defineEmits<{ refresh: [] }>();
const selected = ref([...props.row.effective]);
const clients = ref<string[]>([]);
const busy = ref(false);
const error = ref("");
const captions: Record<string, string> = {
  admin: "Администратор",
  "apps.list": "Список приложений",
  "apps.get": "Состояние приложения",
  "apps.start": "Запуск",
  "apps.stop": "Остановка",
  "apps.logs": "Чтение журналов",
  "apps.remove": "Удаление приложения",
  "lifecycle.hold": "Удержание своего процесса",
  "lifecycle.list": "Просмотр удержаний",
  "tray.manage": "Управление своим меню",
  "tray.get": "Чтение меню",
  "tray.list": "Обзор трея",
  "autostart.set": "Настройка автозапуска",
  "autostart.status": "Состояние автозапуска",
  "autostart.run": "Запуск очереди",
  "config.reload": "Применение конфигурации",
  "clients.qr": "Получение QR-кода",
  "clients.revoke": "Отзыв доступа клиента",
  "clients.list": "Список клиентов",
  "hub.config": "Настройки Hub",
  "events.emit": "Публикация событий",
  "events.subscribe": "Подписка на события",
};
function title(scope: string) {
  return scope.startsWith("services.")
    ? "Вызов сервиса"
    : (captions[scope.split(".").slice(0, 2).join(".")] ?? "Разрешение");
}
function targetsFor(scope: string) {
  if (
    !/^(apps\.(get|start|stop|logs|remove)|clients\.(qr|revoke)|autostart\.set|tray\.get|lifecycle\.list)\.\*$/.test(
      scope,
    )
  )
    return [];
  const ids = scope.startsWith("clients.") ? clients.value : props.targets;
  const prefix = scope.slice(0, -1);
  const previous = props.row.effective
    .filter((p) => p !== scope && p.startsWith(prefix))
    .map((p) => p.slice(prefix.length));
  return [...new Set([...ids, ...previous])];
}
onMounted(async () => {
  if (props.row.requested.some((p) => p.startsWith("clients.") && p.endsWith(".*"))) {
    try {
      clients.value = (await listPairedClients()).map((c) => c.id);
    } catch {
      error.value = "Не удалось загрузить клиентов.";
    }
  }
});
const dirty = computed(
  () =>
    props.row.launchChanged ||
    props.row.approved.length !== selected.value.length ||
    selected.value.some((p) => !props.row.approved.includes(p)),
);
function toggle(scope: string) {
  if (selected.value.includes(scope)) {
    selected.value = selected.value.filter((p) => p !== scope);
    return;
  }
  if (scope.endsWith(".*") && targetsFor(scope).length)
    selected.value = selected.value.filter((p) => !p.startsWith(scope.slice(0, -1)));
  selected.value.push(scope);
}
async function save(scopes: string[]) {
  let confirmAdmin;
  if (scopes.includes("admin")) {
    confirmAdmin = window.prompt(
      `Администратор сможет запускать произвольные команды от имени пользователя демона. Для подтверждения введите «${props.row.id}».`,
    );
    if (confirmAdmin !== props.row.id) return;
  } else if (
    !scopes.length &&
    !window.confirm(`Отозвать все права «${props.row.id}» и остановить приложение?`)
  )
    return;
  busy.value = true;
  error.value = "";
  try {
    await savePermissions(props.row, scopes, confirmAdmin);
    emit("refresh");
  } catch (err) {
    error.value =
      err instanceof AkbuzatRpcError && err.code === -32015
        ? "Настройки изменились. Обновите данные и проверьте выбор ещё раз."
        : err instanceof Error
          ? err.message
          : String(err);
  } finally {
    busy.value = false;
  }
}
</script>

<template>
  <section class="permissions" aria-label="Разрешения приложения">
    <UiInline justify="between" wrap>
      <strong>Разрешения · {{ row.id }}</strong>
      <UiButton size="sm" appearance="quiet" :disabled="busy" @click="emit('refresh')"
        >Обновить права</UiButton
      >
    </UiInline>
    <UiMessage v-if="row.launchChanged" tone="warning"
      >Параметры запуска изменились. Старые права не действуют.
      <span v-if="row.changedFields.length">Изменены поля {{ row.changedFields.join(", ") }}.</span>
      Проверьте новую конфигурацию.</UiMessage
    >
    <details>
      <summary>Параметры запуска</summary>
      <UiJsonView :value="row.launch" />
    </details>
    <UiHint v-if="row.approved.length">Подтверждено ранее · {{ row.approved.join(", ") }}</UiHint>
    <UiHint v-if="!row.requested.length"
      >Приложение не запросило прав. Добавьте permissions в akbuzat.toml и перезагрузите
      конфигурацию.</UiHint
    >
    <div v-for="scope in [...new Set(row.requested)]" :key="scope" class="scope">
      <label>
        <input
          type="checkbox"
          :disabled="busy"
          :checked="selected.includes(scope)"
          @change="toggle(scope)"
        />
        <span>{{ title(scope) }}<code>{{ scope }}</code></span>
        <UiBadge v-if="row.effective.includes(scope)" tone="success">Выдано</UiBadge>
        <UiBadge
          v-else-if="
            targetsFor(scope).some((id) => row.effective.includes(scope.slice(0, -1) + id))
          "
          tone="info"
          >Частично</UiBadge
        >
        <UiBadge v-else tone="neutral">Запрошено</UiBadge>
      </label>
      <template v-if="targetsFor(scope).length">
        <UiHint
          >Верхний флажок даёт доступ ко всем текущим и будущим
          {{ scope.startsWith("clients.") ? "клиентам" : "приложениям" }}. Для выборочного доступа
          отметьте нужные ниже.</UiHint
        >
        <UiInline wrap>
          <label v-for="id in targetsFor(scope)" :key="id">
            <input
              v-model="selected"
              type="checkbox"
              :value="scope.slice(0, -1) + id"
              :disabled="busy || selected.includes(scope)"
            />{{ id }}
          </label>
        </UiInline>
      </template>
    </div>
    <UiMessage v-if="selected.includes('admin')" tone="danger"
      >Полный доступ к локальному API, включая запуск произвольных команд и привязку
      клиентов.</UiMessage
    >
    <UiMessage v-if="error" tone="danger">{{ error }}</UiMessage>
    <template v-if="row.requested.length || row.approved.length">
      <UiHint
        >Сохранение заменит весь набор прав и остановит приложение. Новые права вступят в силу при
        следующем запуске.</UiHint
      >
      <UiInline wrap>
        <UiButton
          size="sm"
          appearance="solid"
          tone="accent"
          :busy="busy"
          :disabled="!dirty || !selected.length"
          @click="save(selected)"
          >Сохранить выбор</UiButton
        >
        <UiButton
          v-if="row.approved.length"
          size="sm"
          tone="danger"
          :disabled="busy"
          @click="save([])"
          >Отозвать все</UiButton
        >
      </UiInline>
    </template>
  </section>
</template>

<style scoped>
.permissions,
.scope {
  display: grid;
  gap: var(--sp-2);
  min-width: 0;
  overflow-wrap: anywhere;
}
.permissions {
  padding: var(--sp-3);
  background: var(--bg-sunken);
  border: 1px solid var(--line);
  border-radius: var(--r-md);
  font-size: var(--fs-xs);
}
.scope {
  padding-block: var(--sp-2);
  border-top: 1px solid var(--line);
}
label {
  display: flex;
  align-items: center;
  gap: var(--sp-2);
  cursor: pointer;
}
label span {
  flex: 1;
  min-width: 0;
}
code {
  display: block;
  color: var(--muted);
  font-family: var(--mono);
}
input {
  accent-color: var(--accent);
}
summary {
  cursor: pointer;
  color: var(--muted);
}
details {
  min-width: 0;
}
</style>
