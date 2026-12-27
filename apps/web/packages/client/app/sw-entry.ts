/// <reference lib="ES2023" />
import {
  ReconnectingMuxClient,
  ProxyBodyTooLargeError,
  hexToBytes,
  type TunnelStatusSnapshot,
} from "@akbuzat/core/modules/noise/index.ts";
import {
  deriveHubOriginFromSubdomain,
  hubSocketUrl,
  proxyHtmlStream,
  isSubdomainInternalPath,
  loadProxySession,
  type StoredProxySession,
} from "@akbuzat/core/modules/protocol/index.ts";

interface SwClientsLike {
  claim(): Promise<void>;
}

interface SwFetchEvent {
  request: Request;
  respondWith(response: Promise<Response> | Response): void;
}

interface SwMessageEvent {
  data: unknown;
  ports: ReadonlyArray<MessagePort>;
}

interface SwScopeLike {
  location: Location;
  clients: SwClientsLike;
  skipWaiting(): Promise<void>;
  addEventListener(
    type: "install" | "activate",
    listener: (ev: { waitUntil(p: Promise<unknown>): void }) => void,
  ): void;
  addEventListener(type: "fetch", listener: (ev: SwFetchEvent) => void): void;
  addEventListener(type: "message", listener: (ev: SwMessageEvent) => void): void;
}

const sw = globalThis as unknown as SwScopeLike;

let activeSession: StoredProxySession | null = null;
let activeFingerprint = "";
let activeMux: ReconnectingMuxClient | null = null;

function sessionFingerprint(session: StoredProxySession): string {
  return `${session.app}:${session.hub}:${session.route}:${session.privateKeyHex.slice(0, 16)}`;
}

async function ensureSession(
  forceReload = false,
): Promise<{ session: StoredProxySession; mux: ReconnectingMuxClient }> {
  if (forceReload || !activeSession) {
    activeSession = await loadProxySession();
  }
  if (!activeSession) {
    throw new Error("Сессия E2E-прокси не найдена. Откройте приложение заново из Akbuzat Hub.");
  }
  if (activeSession.expiresAtMs > 0 && Date.now() >= activeSession.expiresAtMs) {
    activeMux?.close();
    activeMux = null;
    activeFingerprint = "";
    throw new Error("Сессия E2E-прокси истекла. Откройте приложение заново из Akbuzat Hub.");
  }
  const fp = sessionFingerprint(activeSession);
  if (activeMux && activeFingerprint === fp) {
    return { session: activeSession, mux: activeMux };
  }
  activeMux?.close();
  activeMux = new ReconnectingMuxClient({
    url: hubSocketUrl({ hub: activeSession.hub, route: activeSession.route }, "join"),
    localPrivateKey: hexToBytes(activeSession.privateKeyHex),
    remotePublicKey: hexToBytes(activeSession.publicHex),
    retries: 15,
    retryDelayMs: 120,
    keepaliveMs: 20_000,
    autoReconnect: true,
    expiresAtMs: activeSession.expiresAtMs,
  });
  activeFingerprint = fp;
  return { session: activeSession, mux: activeMux };
}

async function syncSession(): Promise<void> {
  try {
    const next = await loadProxySession();
    if (!next) {
      activeMux?.close();
      activeMux = null;
      activeSession = null;
      activeFingerprint = "";
      return;
    }
    activeSession = next;
    const fp = sessionFingerprint(next);
    if (activeMux && activeFingerprint !== fp) {
      activeMux.close();
      activeMux = null;
      activeFingerprint = "";
    }
  } catch {
    /* ignore IndexedDB read failure */
  }
}

function collectRequestHeaders(request: Request): Array<[string, string]> {
  const headers: Array<[string, string]> = [];
  request.headers.forEach((value, key) => {
    headers.push([key, value]);
  });
  return headers;
}

async function handleProxiedFetch(event: SwFetchEvent): Promise<Response> {
  const url = new URL(event.request.url);
  try {
    const { session, mux } = await ensureSession(false);
    const method = event.request.method.toUpperCase();
    const hasBody = method !== "GET" && method !== "HEAD";
    const res = await mux.proxyHttp({
      app: session.app,
      method,
      path: `${url.pathname}${url.search}`,
      headers: collectRequestHeaders(event.request),
      body: hasBody ? event.request.body : null,
      useCookies: event.request.credentials !== "omit",
      signal: event.request.signal,
    });

    const outHeaders = new Headers();
    let contentType = "";

    for (const [key, value] of res.headers) {
      const lower = key.toLowerCase();
      if (lower === "content-type") contentType = value.toLowerCase();
      if (lower === "set-cookie") continue;
      outHeaders.append(key, value);
    }

    const noBodyStatus = res.status === 204 || res.status === 205 || res.status === 304;
    if (noBodyStatus || method === "HEAD") {
      return new Response(null, { status: res.status, headers: outHeaders });
    }

    if (contentType.split(";")[0].trim() === "text/html" && res.status !== 206) {
      try {
        return new Response(proxyHtmlStream(res.body, outHeaders), {
          status: res.status,
          headers: outHeaders,
        });
      } catch (error) {
        res.abort();
        throw error;
      }
    }

    return new Response(res.body, { status: res.status, headers: outHeaders });
  } catch (err) {
    if (err instanceof ProxyBodyTooLargeError) {
      return new Response(err.message, { status: 413 });
    }
    const msg = err instanceof Error ? err.message : String(err);
    const hubHref = activeSession?.hubOrigin || deriveHubOriginFromSubdomain(sw.location.origin);
    return new Response(
      `<!doctype html><meta charset="utf-8"><title>Akbuzat E2E Proxy</title>` +
        `<style>body{font-family:system-ui,sans-serif;background:#10100f;color:#ecece8;padding:32px;max-width:600px;margin:0 auto}a{color:#7cc4ff}</style>` +
        `<h2>Не удалось открыть приложение через E2E Proxy</h2><p>${msg.replace(/</g, "&lt;")}</p>` +
        `<p><a href="${hubHref.replace(/"/g, "&quot;")}">Вернуться в Akbuzat Hub</a></p>`,
      {
        status: 502,
        headers: {
          "content-type": "text/html; charset=utf-8",
          "cache-control": "no-store",
        },
      },
    );
  }
}

async function handleWsOpenMessage(
  data: { path: string; protocols?: string[] },
  port: MessagePort,
): Promise<void> {
  try {
    const { session, mux } = await ensureSession(false);
    const handle = await mux.openWs(
      {
        app: session.app,
        path: data.path,
        protocols: data.protocols ?? [],
      },
      {
        onText(text) {
          port.postMessage({ type: "text", data: text });
        },
        onBinary(bytes) {
          port.postMessage({ type: "binary", data: bytes });
        },
        onClose(code, reason) {
          port.postMessage({ type: "close", code, reason });
          port.close();
        },
      },
    );
    port.onmessage = (ev) => {
      const msg = ev.data as
        | { type: "text"; data: string }
        | { type: "binary"; data: Uint8Array }
        | { type: "close"; code?: number; reason?: string }
        | undefined;
      if (!msg) return;
      try {
        if (msg.type === "text") handle.sendText(msg.data);
        else if (msg.type === "binary") handle.sendBinary(msg.data);
        else if (msg.type === "close") handle.close(msg.code ?? 1000, msg.reason ?? "");
      } catch {
        handle.close(1011, "send error");
      }
    };
    port.postMessage({ type: "open", protocol: handle.protocol });
  } catch (err) {
    port.postMessage({ type: "error" });
    port.postMessage({
      type: "close",
      code: 1006,
      reason: err instanceof Error ? err.message : String(err),
    });
    port.close();
  }
}

sw.addEventListener("install", (event) => {
  event.waitUntil(sw.skipWaiting());
});

sw.addEventListener("activate", (event) => {
  event.waitUntil(sw.clients.claim());
});

sw.addEventListener("fetch", (event) => {
  const url = new URL(event.request.url);
  if (url.origin !== sw.location.origin) return;
  if (isSubdomainInternalPath(url.pathname)) return;
  event.respondWith(handleProxiedFetch(event));
});

sw.addEventListener("message", (event) => {
  const msg = event.data as Record<string, unknown> | null;
  if (!msg || typeof msg !== "object") return;
  if (msg.type === "akbuzat:sync-session") {
    void syncSession().then(() => {
      event.ports[0]?.postMessage({ ok: true });
    });
    return;
  }
  if (msg.type === "akbuzat:ws-open" && event.ports[0]) {
    void handleWsOpenMessage(
      {
        path: typeof msg.path === "string" ? msg.path : "/",
        protocols: Array.isArray(msg.protocols)
          ? msg.protocols.filter((p): p is string => typeof p === "string")
          : [],
      },
      event.ports[0],
    );
    return;
  }
  if (msg.type === "akbuzat:status" && event.ports[0]) {
    const status: TunnelStatusSnapshot = activeMux
      ? activeMux.getStatus()
      : { state: "idle", latencyMs: null, lastError: null };
    event.ports[0].postMessage(status);
  }
});
