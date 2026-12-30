import {
  AkbuzatRpcError,
  type AkbuzatEvent,
  type ApiSchemaResponse,
  type AppLogsResponse,
  type AppMetrics,
  type AppStatus,
  type AutostartRunResult,
  type AutostartStatus,
  type ConfigReloadResult,
  type HubConfigInfo,
  type JsonRpcResponse,
  type LeaseInfo,
  type OperatorSession,
  type PairedClientSummary,
  type PeerInvitation,
  type RestartPolicy,
} from "@akbuzat/core/modules/protocol/index.ts";

let nextRpcId = 1;

export async function fetchOperatorSession(): Promise<OperatorSession> {
  const response = await fetch("/api/v1/session", { credentials: "same-origin" });
  if (!response.ok) throw new Error(`Демон недоступен (HTTP ${response.status})`);
  return (await response.json()) as OperatorSession;
}

export async function loginOperator(token: string): Promise<void> {
  const response = await fetch("/api/v1/session", {
    method: "POST",
    credentials: "same-origin",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ token: token.trim() }),
  });
  if (response.status === 401) throw new Error("Неверный токен оператора");
  if (response.status === 403) throw new Error("Запрос отклонён политикой Origin/CSRF");
  if (!response.ok) throw new Error(`Ошибка входа (HTTP ${response.status})`);
}

export async function logoutOperator(): Promise<void> {
  await fetch("/api/v1/session", {
    method: "DELETE",
    credentials: "same-origin",
  });
}

export async function callOperatorRpc<T = unknown>(
  method: string,
  params: Record<string, unknown> = {},
): Promise<T> {
  const response = await fetch("/api/v1/rpc", {
    method: "POST",
    credentials: "same-origin",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      jsonrpc: "2.0",
      id: nextRpcId++,
      method,
      params,
    }),
  });
  if (response.status === 401) {
    throw new Error("Требуется авторизация оператора");
  }
  if (!response.ok) {
    throw new Error(`HTTP ${response.status}`);
  }
  const reply = (await response.json()) as JsonRpcResponse<T>;
  if (reply.error) {
    throw new AkbuzatRpcError(reply.error.code, reply.error.message);
  }
  return reply.result as T;
}

export async function listAppsWithStatus(): Promise<AppStatus[]> {
  const ids = await callOperatorRpc<string[]>("apps.list");
  return await Promise.all(ids.map((id) => callOperatorRpc<AppStatus>("apps.get", { id })));
}

export async function startApp(id: string): Promise<AppStatus> {
  return await callOperatorRpc<AppStatus>("apps.start", { id });
}

export async function stopApp(id: string): Promise<AppStatus> {
  return await callOperatorRpc<AppStatus>("apps.stop", { id });
}

export async function fetchAppLogs(id: string, tail = 200): Promise<AppLogsResponse> {
  return await callOperatorRpc<AppLogsResponse>("apps.logs", { id, tail });
}

export async function fetchAppMetrics(id: string): Promise<AppMetrics> {
  return await callOperatorRpc<AppMetrics>("apps.metrics", { id });
}

export async function addApp(
  config: Record<string, unknown>,
  persist = true,
): Promise<{ id: string; added: boolean; persisted: boolean }> {
  return await callOperatorRpc<{ id: string; added: boolean; persisted: boolean }>("apps.add", {
    config,
    persist,
  });
}

export async function removeApp(
  id: string,
  persist = true,
): Promise<{ id: string; removed: boolean; persisted: boolean }> {
  return await callOperatorRpc<{ id: string; removed: boolean; persisted: boolean }>(
    "apps.remove",
    { id, persist },
  );
}

export async function reloadConfig(): Promise<ConfigReloadResult> {
  return await callOperatorRpc<ConfigReloadResult>("config.reload", {});
}

export async function fetchAutostartStatus(): Promise<AutostartStatus> {
  return await callOperatorRpc<AutostartStatus>("autostart.status", {});
}

export async function runAutostart(force = true): Promise<AutostartRunResult> {
  return await callOperatorRpc<AutostartRunResult>("autostart.run", { force });
}

export async function setAppAutostart(params: {
  id: string;
  enabled?: boolean;
  order?: number;
  delaySeconds?: number;
  restart?: RestartPolicy;
  restartDelaySeconds?: number;
  maxRestarts?: number | null;
  persist?: boolean;
}): Promise<{ id: string; autostart: boolean; restart: RestartPolicy; persisted: boolean }> {
  return await callOperatorRpc("autostart.set", params);
}

export async function holdAppLease(
  app: string,
  reason: string,
  ttl: number,
): Promise<{ id: string; ttl: number }> {
  return await callOperatorRpc<{ id: string; ttl: number }>("lifecycle.hold", { app, reason, ttl });
}

export async function renewAppLease(app: string, id: string): Promise<{ id: string; ttl: number }> {
  return await callOperatorRpc<{ id: string; ttl: number }>("lifecycle.renew", { app, id });
}

export async function releaseAppLease(app: string, id: string): Promise<boolean> {
  return await callOperatorRpc<boolean>("lifecycle.release", { app, id });
}

export async function listAppLeases(app: string): Promise<LeaseInfo[]> {
  return await callOperatorRpc<LeaseInfo[]>("lifecycle.list", { app });
}

export async function listServices(): Promise<string[]> {
  return await callOperatorRpc<string[]>("services.list");
}

export async function callService(
  method: string,
  params: Record<string, unknown>,
  operation?: string,
): Promise<unknown> {
  return await callOperatorRpc("services.call", {
    method,
    params,
    ...(operation ? { operation } : {}),
  });
}

export async function cancelService(id: string): Promise<boolean> {
  return await callOperatorRpc<boolean>("services.cancel", { id });
}

export async function emitEvent(topic: string, data: unknown): Promise<boolean> {
  return await callOperatorRpc<boolean>("events.emit", { topic, data });
}

export async function fetchApiSchema(): Promise<ApiSchemaResponse> {
  return await callOperatorRpc<ApiSchemaResponse>("api.schema");
}

export async function listPairedClients(): Promise<PairedClientSummary[]> {
  return await callOperatorRpc<PairedClientSummary[]>("clients.list");
}

export async function pairClient(input: {
  id: string;
  hub: string;
  publicKey: string;
  permissions: string[];
}): Promise<{ invitation: PeerInvitation; qrDataUrl: string | null }> {
  return await callOperatorRpc<{ invitation: PeerInvitation; qrDataUrl: string | null }>(
    "clients.pair",
    input,
  );
}

export async function revokeClient(id: string): Promise<void> {
  await callOperatorRpc<boolean>("clients.revoke", { id });
}

export async function fetchClientQr(id: string): Promise<{ dataUrl: string }> {
  return await callOperatorRpc<{ dataUrl: string }>("clients.qr", { id });
}

export async function fetchHubConfig(): Promise<HubConfigInfo> {
  return await callOperatorRpc<HubConfigInfo>("hub.config", {});
}

export interface OperatorEventSubscription {
  close(): void;
}

/** Subscribes directly to the daemon's native `/api/v1/rpc` WebSocket stream. */
export function subscribeOperatorEvents(
  topics: string[],
  handlers: {
    onReady?: (topics: string[]) => void;
    onMessage: (event: AkbuzatEvent) => void;
    onError?: (message: string) => void;
  },
): OperatorEventSubscription {
  const protocol = location.protocol === "https:" ? "wss:" : "ws:";
  const ws = new WebSocket(`${protocol}//${location.host}/api/v1/rpc`);
  let closed = false;
  let seq = 1;

  ws.addEventListener("open", () => {
    for (const topic of topics) {
      ws.send(
        JSON.stringify({
          jsonrpc: "2.0",
          id: seq++,
          method: "events.subscribe",
          params: { topic },
        }),
      );
    }
    handlers.onReady?.(topics);
  });

  ws.addEventListener("message", (ev) => {
    if (typeof ev.data !== "string") return;
    try {
      const msg = JSON.parse(ev.data) as {
        method?: string;
        params?: AkbuzatEvent;
        error?: { message?: string };
      };
      if (msg.method === "events.message" && msg.params) {
        handlers.onMessage(msg.params);
      } else if (msg.error?.message) {
        handlers.onError?.(msg.error.message);
      }
    } catch {
      /* ignore malformed frame */
    }
  });

  ws.addEventListener("error", () => {
    if (!closed) handlers.onError?.("Ошибка WebSocket-соединения с демоном");
  });

  ws.addEventListener("close", () => {
    if (!closed) {
      closed = true;
      handlers.onError?.("WebSocket-подписка закрыта");
    }
  });

  return {
    close() {
      if (closed) return;
      closed = true;
      ws.close();
    },
  };
}

export interface PendingPermissionRequest {
  id: string;
  name: string;
  reason?: string;
  createdAt: number;
}

export interface AppPermissions {
  id: string;
  revision: string;
  requested: string[];
  pendingRequests?: PendingPermissionRequest[];
  approved: string[];
  effective: string[];
  launchChanged: boolean;
  changedFields: string[];
  launch: Record<string, unknown> | null;
}

export function listPermissions() {
  return callOperatorRpc<AppPermissions[]>("permissions.list");
}

export function savePermissions(row: AppPermissions, selected: string[], confirmAdmin?: string) {
  const { id, revision } = row;
  if (!selected.length) return callOperatorRpc("permissions.revoke", { id, revision });
  return callOperatorRpc("permissions.grant", {
    id,
    revision,
    permissions: selected,
    confirmAdmin,
  });
}

export function denyPermissions(row: AppPermissions, permissions?: string[]) {
  const { id, revision } = row;
  return callOperatorRpc("permissions.deny", permissions?.length ? { id, revision, permissions } : { id, revision });
}
