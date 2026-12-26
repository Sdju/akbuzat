<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from "vue";
import { RouterLink, useRoute } from "vue-router";
import type { OperatorSession } from "@akbuzat/core/modules/protocol/index.ts";
import { copyToClipboard } from "../../common/format.ts";
import {
  fetchOperatorSession,
  loginOperator,
  logoutOperator,
} from "../../modules/operator-api/index.ts";
import { ThemeSwitcher } from "../../modules/theme/index.ts";
import { UiBadge } from "../../modules/ui/UiBadge/index.ts";
import { UiBrandLogo } from "../../modules/ui/UiBrandLogo/index.ts";
import { UiButton } from "../../modules/ui/UiButton/index.ts";
import { UiCard } from "../../modules/ui/UiCard/index.ts";
import { UiControl } from "../../modules/ui/UiControl/index.ts";
import { UiField } from "../../modules/ui/UiField/index.ts";
import { UiHeading } from "../../modules/ui/UiHeading/index.ts";
import { UiHint } from "../../modules/ui/UiHint/index.ts";
import { UiInline } from "../../modules/ui/UiInline/index.ts";
import { UiMessage } from "../../modules/ui/UiMessage/index.ts";
import { UiSpinner } from "../../modules/ui/UiSpinner/index.ts";
import { UiStatusDot } from "../../modules/ui/UiStatusDot/index.ts";
import { AppIcon } from "../../modules/ui/icons/index.ts";

const route = useRoute();
const session = ref<OperatorSession | null>(null);
const loading = ref(true);
const daemonError = ref("");
const tokenInput = ref("");
const showToken = ref(false);
const loggingIn = ref(false);
const loginError = ref("");
const copiedCmd = ref(false);
const copiedRuntime = ref(false);
let timer: ReturnType<typeof setInterval> | undefined;

const navItems = [
  { to: "/", label: "Приложения", icon: "box" },
  { to: "/services", label: "Сервисы", icon: "wrench" },
  { to: "/events", label: "События", icon: "activity" },
  { to: "/clients", label: "Клиенты и QR", icon: "smartphone" },
  { to: "/rpc", label: "API-песочница", icon: "terminal" },
];

const tokenCommand = computed(() => {
  const dir = session.value?.runtimeDir || "$AKBUZAT_RUNTIME";
  return `cat "${dir}/client.json"`;
});

async function refreshSession() {
  try {
    session.value = await fetchOperatorSession();
    daemonError.value = "";
  } catch (err) {
    session.value = null;
    daemonError.value = err instanceof Error ? err.message : String(err);
  } finally {
    loading.value = false;
  }
}

async function handleLogin() {
  if (!tokenInput.value.trim()) return;
  loggingIn.value = true;
  loginError.value = "";
  try {
    await loginOperator(tokenInput.value);
    tokenInput.value = "";
    showToken.value = false;
    await refreshSession();
  } catch (err) {
    loginError.value = err instanceof Error ? err.message : String(err);
  } finally {
    loggingIn.value = false;
  }
}

async function handleLogout() {
  await logoutOperator();
  await refreshSession();
}

async function copyTokenCommand() {
  copiedCmd.value = await copyToClipboard(tokenCommand.value);
  setTimeout(() => {
    copiedCmd.value = false;
  }, 1500);
}

async function copyRuntimePath() {
  if (!session.value?.runtimeDir) return;
  copiedRuntime.value = await copyToClipboard(session.value.runtimeDir);
  setTimeout(() => {
    copiedRuntime.value = false;
  }, 1500);
}

onMounted(() => {
  void refreshSession();
  timer = setInterval(() => void refreshSession(), 10_000);
});

onBeforeUnmount(() => {
  if (timer) clearInterval(timer);
});
</script>

<template>
  <div class="shell">
    <header class="topbar">
      <UiInline :gap="3">
        <RouterLink to="/" class="brand">
          <UiBrandLogo :height="24" />
          <span class="role-label">operator</span>
        </RouterLink>
        <UiBadge
          :tone="session ? 'success' : 'danger'"
          :title="daemonError || session?.runtimeDir || ''"
        >
          <UiStatusDot :tone="session ? 'success' : 'danger'" :size="6" />
          <span>{{ session ? "Демон онлайн" : "Демон недоступен" }}</span>
        </UiBadge>
      </UiInline>

      <UiInline :gap="2" wrap>
        <UiButton size="sm" appearance="quiet" href="/remote.html">
          <AppIcon name="shield" />
          <span>Hub-клиент</span>
        </UiButton>
        <UiButton v-if="session?.authenticated" size="sm" appearance="quiet" @click="handleLogout">
          Выйти
        </UiButton>
        <ThemeSwitcher />
      </UiInline>
    </header>

    <div class="body">
      <aside v-if="session?.authenticated" class="sidebar" aria-label="Навигация оператора">
        <nav class="nav-list">
          <RouterLink
            v-for="item in navItems"
            :key="item.to"
            :to="item.to"
            class="nav-link"
            :class="{ active: route.path === item.to }"
          >
            <AppIcon :name="item.icon" />
            <span>{{ item.label }}</span>
          </RouterLink>
        </nav>

        <div v-if="session.runtimeDir" class="runtime-info">
          <UiInline justify="between">
            <span class="runtime-label">AKBUZAT_RUNTIME</span>
            <button
              type="button"
              class="runtime-copy"
              :title="copiedRuntime ? 'Скопировано' : 'Скопировать путь'"
              @click="copyRuntimePath"
            >
              <AppIcon :name="copiedRuntime ? 'check' : 'copy'" />
            </button>
          </UiInline>
          <code class="runtime-path" :title="session.runtimeDir">{{ session.runtimeDir }}</code>
        </div>
      </aside>

      <main class="main" :class="{ centered: !session?.authenticated }">
        <div class="container">
          <UiSpinner v-if="loading" label="Подключение к демону Akbuzat…" />

          <UiCard v-else-if="!session" tone="danger" class="auth-card">
            <UiInline :gap="2">
              <AppIcon name="alert-circle" />
              <UiHeading as="h1" size="lg">Демон Akbuzat недоступен</UiHeading>
            </UiInline>
            <UiMessage tone="danger">{{ daemonError }}</UiMessage>
            <UiHint>
              Запустите демон командой <code>scripts/run "$AKBUZAT_RUNTIME"</code> и откройте панель
              на <code>https://ui.ak.localhost:8443/</code> (или передайте
              <code>AKBUZAT_RUNTIME</code> в <code>vp dev</code>).
            </UiHint>
            <div>
              <UiButton size="sm" @click="refreshSession">
                <AppIcon name="refresh-cw" />
                <span>Повторить</span>
              </UiButton>
            </div>
          </UiCard>

          <UiCard v-else-if="!session.authenticated" class="auth-card">
            <UiInline :gap="2">
              <UiBrandLogo variant="mark" :height="28" />
              <UiHeading as="h1" size="lg">Вход оператора</UiHeading>
            </UiInline>
            <UiHint>
              Скопируйте поле <code>token</code> из локального файла
              <code>{{ session.runtimeDir || "$AKBUZAT_RUNTIME" }}/client.json</code>. Сессия
              сохранится в защищённой <code>HttpOnly</code> cookie.
            </UiHint>

            <div class="cmd-box">
              <code class="cmd-text">{{ tokenCommand }}</code>
              <UiButton
                size="sm"
                appearance="quiet"
                title="Скопировать команду"
                @click="copyTokenCommand"
              >
                <AppIcon :name="copiedCmd ? 'check' : 'copy'" />
                <span>{{ copiedCmd ? "Скопировано" : "Команда" }}</span>
              </UiButton>
            </div>

            <form class="login-form" @submit.prevent="handleLogin">
              <UiField v-slot="{ control }" label="Токен оператора" :error="loginError" required>
                <div class="secret-row">
                  <UiControl
                    v-bind="control"
                    v-model="tokenInput"
                    :type="showToken ? 'text' : 'password'"
                    mono
                    autocomplete="current-password"
                    placeholder="64 hex-символа из client.json"
                  />
                  <UiButton
                    shape="icon"
                    appearance="outline"
                    :title="showToken ? 'Скрыть токен' : 'Показать токен'"
                    @click="showToken = !showToken"
                  >
                    <AppIcon :name="showToken ? 'eye-off' : 'eye'" />
                  </UiButton>
                </div>
              </UiField>

              <UiInline justify="between" wrap>
                <UiHint as="span">Защищает локальный API от других вкладок</UiHint>
                <UiButton
                  type="submit"
                  appearance="solid"
                  tone="accent"
                  :busy="loggingIn"
                  :disabled="!tokenInput.trim()"
                >
                  <AppIcon name="lock" />
                  <span>Войти</span>
                </UiButton>
              </UiInline>
            </form>
          </UiCard>

          <slot v-else />
        </div>
      </main>
    </div>
  </div>
</template>

<style scoped>
.shell {
  min-height: 100dvh;
  display: grid;
  grid-template-rows: auto 1fr;
  background: var(--canvas);
}
.topbar {
  position: sticky;
  top: 0;
  z-index: var(--z-sticky);
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--sp-3);
  padding: var(--sp-2) var(--sp-4);
  border-bottom: 1px solid var(--line);
  background: var(--bg);
  flex-wrap: wrap;
}
.brand {
  display: inline-flex;
  align-items: center;
  gap: var(--sp-2);
  font-weight: 600;
  font-size: var(--fs-md);
  color: var(--text);
}
.role-label {
  color: var(--muted);
  font-weight: 400;
  font-size: var(--fs-xs);
}
.body {
  display: grid;
  grid-template-columns: 232px minmax(0, 1fr);
  min-height: 0;
  min-width: 0;
}
.sidebar {
  position: sticky;
  top: 49px;
  height: calc(100dvh - 49px);
  display: flex;
  flex-direction: column;
  gap: var(--sp-2);
  padding: var(--sp-3);
  border-right: 1px solid var(--line);
  background: var(--bg);
  min-width: 0;
  overflow-y: auto;
}
.nav-list {
  display: flex;
  flex-direction: column;
  gap: 2px;
}
.nav-link {
  position: relative;
  display: flex;
  align-items: center;
  gap: var(--sp-2);
  padding: 9px var(--sp-3);
  border-radius: var(--r-md);
  color: var(--muted);
  font-size: var(--fs-xs);
  white-space: nowrap;
  transition:
    background var(--t-fast),
    color var(--t-fast);
}
.nav-link:hover {
  background: var(--hover);
  color: var(--text);
}
.nav-link.active {
  background: var(--active);
  color: var(--text);
  font-weight: 500;
}
.nav-link.active::before {
  content: "";
  position: absolute;
  left: 0;
  top: 7px;
  bottom: 7px;
  width: 2.5px;
  border-radius: var(--r-full);
  background: var(--accent);
}
.runtime-info {
  margin-top: auto;
  padding: var(--sp-2) var(--sp-3);
  border-top: 1px solid var(--line);
  display: grid;
  gap: 4px;
}
.runtime-label {
  color: var(--faint);
  font-size: var(--fs-2xs);
  letter-spacing: var(--track-label);
}
.runtime-copy {
  display: inline-flex;
  align-items: center;
  color: var(--faint);
  padding: 2px;
  border-radius: var(--r-sm);
}
.runtime-copy:hover {
  color: var(--text);
  background: var(--hover);
}
.runtime-path {
  font-family: var(--mono);
  font-size: var(--fs-2xs);
  color: var(--muted);
  word-break: break-all;
}
.main {
  padding: var(--sp-5);
  min-width: 0;
  overflow-x: hidden;
}
.main.centered {
  display: grid;
  place-items: center;
}
.container {
  width: 100%;
  max-width: 1040px;
  margin: 0 auto;
  min-width: 0;
}
.auth-card {
  max-width: 500px;
  margin: 0 auto;
}
.cmd-box {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--sp-2);
  padding: var(--sp-2) var(--sp-3);
  border: 1px solid var(--line);
  border-radius: var(--r-md);
  background: var(--bg-sunken);
  min-width: 0;
}
.cmd-text {
  font-family: var(--mono);
  font-size: var(--fs-2xs);
  color: var(--text-2);
  overflow-x: auto;
  white-space: nowrap;
}
.login-form {
  display: grid;
  gap: var(--sp-3);
}
.secret-row {
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto;
  gap: var(--sp-2);
  align-items: center;
}
@media (max-width: 820px) {
  .body {
    grid-template-columns: minmax(0, 1fr);
  }
  .sidebar {
    position: static;
    height: auto;
    border-right: 0;
    border-bottom: 1px solid var(--line);
    padding: var(--sp-2) var(--sp-3);
  }
  .nav-list {
    flex-direction: row;
    overflow-x: auto;
    gap: var(--sp-1);
  }
  .nav-link.active::before {
    left: 10px;
    right: 10px;
    top: auto;
    bottom: 0;
    width: auto;
    height: 2px;
  }
  .runtime-info {
    display: none;
  }
  .main {
    padding: var(--sp-3);
  }
}
</style>
