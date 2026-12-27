export type ParamKind = "string" | "number" | "json" | "list";

export interface ParamFieldSpec {
  name: string;
  required: boolean;
  kind: ParamKind;
  placeholder: string;
  hint?: string;
}

export interface MethodGroup {
  id: string;
  title: string;
  prefixes: string[];
}

export const STREAM_ONLY_METHODS = new Set(["events.subscribe", "events.unsubscribe"]);

export const METHOD_GROUPS: MethodGroup[] = [
  { id: "apps", title: "Приложения", prefixes: ["apps.", "permissions."] },
  { id: "autostart", title: "Автозагрузка", prefixes: ["autostart."] },
  { id: "lifecycle", title: "Удержания", prefixes: ["lifecycle."] },
  { id: "services", title: "Сервисы", prefixes: ["services."] },
  { id: "events", title: "События", prefixes: ["events."] },
  { id: "clients", title: "Клиенты и Hub", prefixes: ["clients."] },
  { id: "system", title: "Система и API", prefixes: ["api.", "self.", "config.", "tray."] },
];

const METHOD_DESCRIPTIONS: Record<string, string> = {
  "api.methods": "Вернуть список имён всех доступных методов JSON-RPC.",
  "api.describe": "Получить сигнатуру параметров конкретного метода.",
  "api.schema": "Полная схема API v1 со всеми методами и их параметрами.",
  "self.get": "Информация о текущей сессии: роль, приложение и выданные права.",
  "clients.list": "Список привязанных удалённых клиентов и их прав.",
  "clients.pair": "Привязать новое устройство по X25519-ключу и выдать приглашение.",
  "clients.revoke": "Отозвать доступ удалённого клиента и удалить его привязку.",
  "clients.qr": "Сгенерировать QR-код (PNG Data URL) с приглашением для клиента.",
  "permissions.list": "Запросы приложений и выданные права. Только оператор.",
  "permissions.grant": "Заменить набор разрешений приложения. Только оператор.",
  "permissions.revoke": "Отозвать выбранные или все разрешения. Только оператор.",
  "apps.list": "Список идентификаторов всех приложений из akbuzat.toml.",
  "apps.get": "Статус приложения (запущено/остановлено) и активные удержания.",
  "apps.start": "Запустить процесс приложения и дождаться готовности /healthz.",
  "apps.stop": "Остановить запущенный процесс приложения.",
  "apps.logs": "Получить последние строки stdout/stderr приложения или контейнера.",
  "apps.add": "Динамически зарегистрировать новое приложение или контейнер без перезапуска демона.",
  "apps.remove": "Остановить и удалить приложение из реестра и конфигурации.",
  "autostart.status": "Состояние встроенной системы автозагрузки и перезапуска сервисов.",
  "autostart.run":
    "Запустить все приложения из автозагрузки (с учётом depends_on), которые сейчас остановлены.",
  "autostart.set":
    "Включить/выключить автозагрузку и политику перезапуска (restart) для приложения.",
  "config.reload": "Перечитать akbuzat.toml и обновить маршруты Caddy без перезапуска демона.",
  "lifecycle.list": "Список активных lifecycle-удержаний для приложения.",
  "lifecycle.hold": "Создать удержание, не дающее демону остановить приложение.",
  "lifecycle.renew": "Продлить существующее удержание на его исходный TTL.",
  "lifecycle.release": "Досрочно снять активное удержание по идентификатору.",
  "services.list": "Список зарегистрированных сервисных методов (STDIO и HTTP).",
  "services.call": "Вызвать сервисный метод с параметрами и опциональным ID операции.",
  "services.cancel": "Отменить выполняющийся вызов сервиса по ID операции.",
  "events.emit": "Опубликовать событие в указанную тему для всех подписчиков.",
  "events.subscribe": "Подписаться на поток событий по теме (только WebSocket/STDIO).",
  "events.unsubscribe": "Отписаться от темы в активном потоке (только WebSocket/STDIO).",
};

const PARAM_DEFAULTS: Record<string, { kind: ParamKind; placeholder: string; hint?: string }> = {
  id: { kind: "string", placeholder: "myide" },
  app: { kind: "string", placeholder: "myide", hint: "ID приложения из akbuzat.toml" },
  method: { kind: "string", placeholder: "echo.copy" },
  reason: { kind: "string", placeholder: "Сборка проекта" },
  ttl: { kind: "number", placeholder: "60", hint: "Время жизни в секундах (1–3600)" },
  operation: { kind: "string", placeholder: "job-1", hint: "ID для отмены через services.cancel" },
  topic: { kind: "string", placeholder: "demo.done" },
  hub: { kind: "string", placeholder: "ws://127.0.0.1:4181" },
  publicKey: { kind: "string", placeholder: "64 hex-символа ключа X25519" },
  permissions: {
    kind: "list",
    placeholder: "apps.get.myide, services.echo.copy",
    hint: "Список прав через запятую или пробел",
  },
  params: { kind: "json", placeholder: '{"value": "hello"}', hint: "JSON-объект параметров" },
  data: { kind: "json", placeholder: '{"ok": true}', hint: "Произвольные JSON-данные" },
};

export function describeMethod(method: string): string {
  return METHOD_DESCRIPTIONS[method] ?? "Вызов метода JSON-RPC демона Akbuzat.";
}

export function groupOfMethod(method: string): string {
  for (const g of METHOD_GROUPS) {
    if (g.prefixes.some((p) => method.startsWith(p))) return g.id;
  }
  return "system";
}

export function parseMethodParams(paramsSpec: string): ParamFieldSpec[] {
  return paramsSpec
    .split(/\s+/)
    .map((s) => s.trim())
    .filter(Boolean)
    .map((raw) => {
      const required = !raw.endsWith("?");
      const name = raw.replace(/\?$/, "");
      const meta = PARAM_DEFAULTS[name] ?? { kind: "string" as const, placeholder: "" };
      return {
        name,
        required,
        kind: meta.kind,
        placeholder: meta.placeholder,
        hint: meta.hint,
      };
    });
}

export function buildParamsFromFields(
  specs: ParamFieldSpec[],
  values: Record<string, string>,
): { ok: true; value: Record<string, unknown> } | { ok: false; message: string } {
  const out: Record<string, unknown> = {};
  for (const field of specs) {
    const raw = (values[field.name] ?? "").trim();
    if (!raw) {
      if (field.required) {
        return { ok: false, message: `Заполните обязательное поле «${field.name}»` };
      }
      continue;
    }
    if (field.kind === "number") {
      const num = Number(raw);
      if (!Number.isFinite(num)) {
        return { ok: false, message: `Поле «${field.name}» должно быть числом` };
      }
      out[field.name] = num;
    } else if (field.kind === "list") {
      out[field.name] = raw
        .split(/[\s,]+/)
        .map((s) => s.trim())
        .filter(Boolean);
    } else if (field.kind === "json") {
      try {
        out[field.name] = JSON.parse(raw);
      } catch {
        return { ok: false, message: `Некорректный JSON в поле «${field.name}»` };
      }
    } else {
      out[field.name] = raw;
    }
  }
  return { ok: true, value: out };
}

export function buildCliCommand(method: string, params: Record<string, unknown>): string {
  const clean = method.trim();
  if (!clean) return "akbuzat api methods";
  if (!Object.keys(params).length) return `akbuzat call ${clean}`;
  const serialized = JSON.stringify(params).replace(/'/g, "'\\''");
  return `akbuzat call ${clean} --params '${serialized}'`;
}
