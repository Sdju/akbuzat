import type { RemoteClientStatus } from "@akbuzat/core/modules/protocol/index.ts";

export function summarizeAccess(perms: string[]): string {
  if (!perms.length) return "Права не выданы";
  const hasControl = perms.some((p) => p.startsWith("apps.start.") || p.startsWith("apps.stop."));
  const hasProxy = perms.some((p) => p.startsWith("apps.proxy."));
  const hasServices = perms.some((p) => p.startsWith("services."));
  const hasEvents = perms.some((p) => p.startsWith("events."));
  const hasApps = perms.some((p) => p.startsWith("apps.get."));

  if (hasControl && hasProxy && (hasServices || hasEvents)) return "Полный доступ + E2E Proxy";
  if (hasControl && hasProxy) return "Управление и E2E Proxy";
  if (hasProxy) return "E2E Proxy";
  if (hasControl && (hasServices || hasEvents)) return "Полный доступ";
  if (hasControl) return "Запуск и остановка приложений";
  if (hasApps && !hasServices && !hasEvents) return "Только просмотр";
  return "Настраиваемый доступ";
}

export function statusTone(status?: RemoteClientStatus): "success" | "warning" | "danger" | "muted" {
  if (!status) return "muted";
  if (status.state === "connected" || status.state === "listening") return "success";
  if (status.state === "error") return "danger";
  return "warning";
}

export function statusLabel(status?: RemoteClientStatus): string {
  if (!status) return "Ожидание…";
  if (status.state === "connected") {
    return status.activeSessions > 1
      ? `Подключён (${status.activeSessions} сессии)`
      : "Подключён";
  }
  if (status.state === "listening") return "Готов на Hub";
  if (status.state === "error") return "Ошибка Hub";
  return "Подключение к Hub…";
}
