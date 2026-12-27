import {
  PROXY_BOOT_PATH,
  clearProxySession,
  decodeProxyBootstrapHash,
  deriveHubOriginFromSubdomain,
  loadProxySession,
  saveProxySession,
  type StoredProxySession,
} from "@akbuzat/core/modules/protocol/index.ts";

const RELOAD_GUARD_KEY = "akbuzat:proxy:boot-reloads";

function escapeHtml(text: string): string {
  return text.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
}

function renderStatus(title: string, message: string, hubOrigin?: string): void {
  const root = document.getElementById("ak-proxy-boot");
  if (!root) return;
  const link = hubOrigin
    ? `<a class="btn" href="${escapeHtml(hubOrigin)}">Открыть Akbuzat Hub</a>`
    : "";
  root.innerHTML = `<h1>${escapeHtml(title)}</h1><p>${escapeHtml(message)}</p>${link}`;
}

function canReloadNow(): boolean {
  try {
    const raw = sessionStorage.getItem(RELOAD_GUARD_KEY);
    const now = Date.now();
    const parsed = raw ? (JSON.parse(raw) as { count: number; at: number }) : null;
    if (parsed && now - parsed.at < 10_000) {
      if (parsed.count >= 2) return false;
      sessionStorage.setItem(
        RELOAD_GUARD_KEY,
        JSON.stringify({ count: parsed.count + 1, at: parsed.at }),
      );
      return true;
    }
    sessionStorage.setItem(RELOAD_GUARD_KEY, JSON.stringify({ count: 1, at: now }));
    return true;
  } catch {
    return true;
  }
}

async function notifyServiceWorkerSync(): Promise<void> {
  const reg = await navigator.serviceWorker.ready;
  const target = navigator.serviceWorker.controller ?? reg.active;
  if (!target) return;
  await new Promise<void>((resolve) => {
    const ch = new MessageChannel();
    const timer = setTimeout(resolve, 2000);
    ch.port1.onmessage = () => {
      clearTimeout(timer);
      resolve();
    };
    target.postMessage({ type: "akbuzat:sync-session" }, [ch.port2]);
  });
}

async function bootstrap(): Promise<void> {
  const fallbackHubOrigin = deriveHubOriginFromSubdomain(window.location.origin);

  let session: StoredProxySession | null = null;
  const fromHash = decodeProxyBootstrapHash(window.location.hash);
  if (fromHash) {
    // Strip ephemeral key material from the URL bar and browser history immediately.
    history.replaceState(null, "", `${window.location.pathname}${window.location.search}`);
    session = {
      app: fromHash.app,
      hub: fromHash.hub,
      route: fromHash.route,
      publicHex: fromHash.publicHex,
      privateKeyHex: fromHash.privateKeyHex,
      hubOrigin: fromHash.hubOrigin,
      expiresAtMs: fromHash.expiresAtMs,
    };
    await saveProxySession(session);
  } else {
    session = await loadProxySession();
  }

  const hubOrigin = session?.hubOrigin || fallbackHubOrigin;
  if (!session) {
    renderStatus(
      "Сессия E2E-прокси не найдена",
      "Откройте приложение из панели Akbuzat Hub, чтобы получить изолированную сессию доступа.",
      hubOrigin,
    );
    return;
  }

  if (session.expiresAtMs > 0 && Date.now() >= session.expiresAtMs) {
    await clearProxySession().catch(() => {});
    renderStatus(
      "Сессия E2E-прокси истекла",
      "Время жизни временного ключа доступа истекло. Откройте приложение заново из Akbuzat Hub.",
      hubOrigin,
    );
    return;
  }

  if (!("serviceWorker" in navigator)) {
    renderStatus(
      "Service Worker недоступен",
      "Для работы E2E-прокси требуется современный браузер и защищённое соединение HTTPS.",
      hubOrigin,
    );
    return;
  }

  try {
    const reg = await navigator.serviceWorker.register("/sw.js", {
      scope: "/",
      type: "module",
    });
    await navigator.serviceWorker.ready;
    if (!navigator.serviceWorker.controller) {
      await new Promise<void>((resolve) => {
        const timer = setTimeout(resolve, 3000);
        navigator.serviceWorker.addEventListener(
          "controllerchange",
          () => {
            clearTimeout(timer);
            resolve();
          },
          { once: true },
        );
      });
    }
    if (reg.waiting) {
      reg.waiting.postMessage({ type: "akbuzat:sync-session" });
    }
    await notifyServiceWorkerSync();
  } catch (err) {
    const msg = err instanceof Error ? err.message : String(err);
    renderStatus(
      "Не удалось активировать E2E-прокси",
      `Ошибка регистрации Service Worker: ${msg}`,
      hubOrigin,
    );
    return;
  }

  if (!canReloadNow()) {
    renderStatus(
      "Service Worker не перехватил страницу",
      "Обновите вкладку обычной перезагрузкой (без Ctrl+Shift+R) или откройте приложение снова из Akbuzat Hub.",
      hubOrigin,
    );
    return;
  }
  if (window.location.pathname === PROXY_BOOT_PATH) {
    window.location.replace("/");
  } else {
    window.location.reload();
  }
}

void bootstrap();
