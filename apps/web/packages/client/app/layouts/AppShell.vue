<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref } from "vue";
import { RouterLink, useRoute } from "vue-router";
import type { OperatorSession } from "@akbuzat/core/modules/protocol/index.ts";
import {
  fetchOperatorSession,
  loginOperator,
  logoutOperator,
} from "../../modules/operator-api/index.ts";
import { ThemeSwitcher } from "../../modules/theme/index.ts";
import { UiBadge } from "../../modules/ui/UiBadge/index.ts";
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
const loggingIn = ref(false);
const loginError = ref("");
let timer: ReturnType<typeof setInterval> | undefined;

const navItems = [
  { to: "/", label: "Приложения", icon: "box" },
  { to: "/services", label: "Сервисы", icon: "wrench" },
  { to: "/events", label: "События", icon: "activity" },
  { to: "/clients", label: "Клиенты и QR", icon: "smartphone" },
  { to: "/rpc", label: "RPC и схема", icon: "terminal" },
];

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
        <a href="/" class="brand">
          <img src="/favicon.svg" alt="" width="24" height="24" />
          <span>akbuzat</span>
          <span class="role-label">operator</span>
        </a>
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

        <div v-if="session.runtimeDir" class="runtime-info">
          <span class="runtime-label">AKBUZAT_RUNTIME</span>
          <code class="runtime-path">{{ session.runtimeDir }}</code>
        </div>
      </aside>

      <main class="main" :class="{ centered: !session?.authenticated }">
        <div class="container">
          <UiSpinner v-if="loading" label="Подключение к демону Akbuzat…" />

          <UiCard v-else-if="!session" tone="danger" class="auth-card">
            <UiHeading as="h1" size="lg">Демон Akbuzat недоступен</UiHeading>
            <UiMessage tone="danger">{{ daemonError }}</UiMessage>
            <UiHint>
              Запустите демон (`scripts/run "$AKBUZAT_RUNTIME"`) и откройте интерфейс напрямую на
              адресе демона (`https://ui.ak.localhost:8443/`) либо передайте `AKBUZAT_RUNTIME` в `vp
              dev`.
            </UiHint>
            <div>
              <UiButton size="sm" @click="refreshSession">
                <AppIcon name="refresh-cw" />
                <span>Повторить</span>
              </UiButton>
            </div>
          </UiCard>

          <UiCard v-else-if="!session.authenticated" class="auth-card">
            <UiHeading as="h1" size="lg">Вход оператора</UiHeading>
            <UiHint>
              Введите операторский токен из <code>{{ session.runtimeDir }}/client.json</code>. Демон
              установит защищённую HttpOnly SameSite=Strict сессию, не сохраняя секрет в JS.
            </UiHint>
            <form class="login-form" @submit.prevent="handleLogin">
              <UiField label="Токен оператора" required>
                <UiControl
                  v-model="tokenInput"
                  type="password"
                  mono
                  autocomplete="current-password"
                  placeholder="64 hex-символа из client.json"
                />
              </UiField>
              <UiMessage v-if="loginError" tone="danger">{{ loginError }}</UiMessage>
              <div>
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
              </div>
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
  grid-template-columns: auto 1fr;
  min-height: 0;
}
.sidebar {
  width: 224px;
  display: flex;
  flex-direction: column;
  gap: var(--sp-1);
  padding: var(--sp-3);
  border-right: 1px solid var(--line);
  background: var(--bg);
}
.nav-link {
  display: flex;
  align-items: center;
  gap: var(--sp-2);
  padding: var(--sp-2) var(--sp-3);
  border-radius: var(--r-md);
  color: var(--muted);
  font-size: var(--fs-xs);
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
.runtime-path {
  font-family: var(--mono);
  font-size: var(--fs-2xs);
  color: var(--muted);
  word-break: break-all;
}
.main {
  padding: var(--sp-5);
  overflow-x: hidden;
}
.main.centered {
  display: grid;
  place-items: center;
}
.container {
  width: 100%;
  max-width: 980px;
  margin: 0 auto;
}
.auth-card {
  max-width: 460px;
  margin: 0 auto;
}
.login-form {
  display: grid;
  gap: var(--sp-3);
}
@media (max-width: 820px) {
  .body {
    grid-template-columns: 1fr;
  }
  .sidebar {
    width: auto;
    flex-direction: row;
    overflow-x: auto;
    border-right: 0;
    border-bottom: 1px solid var(--line);
    padding: var(--sp-2);
  }
  .runtime-info {
    display: none;
  }
  .main {
    padding: var(--sp-3);
  }
}
</style>
