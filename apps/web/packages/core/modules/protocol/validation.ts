import { isHex64, peerInvitationSchema, type PeerInvitation } from "./types.ts";

export class AkbuzatRpcError extends Error {
  readonly code: number;

  constructor(code: number, message: string) {
    super(message);
    this.name = "AkbuzatRpcError";
    this.code = code;
  }
}

export function validateHubUrl(raw: string): string {
  const trimmed = raw.trim().replace(/\/+$/, "");
  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    throw new Error("Некорректный адрес Hub (ожидается wss://host или ws://127.0.0.1[:port])");
  }
  const loopback =
    parsed.hostname === "127.0.0.1" ||
    parsed.hostname === "localhost" ||
    parsed.hostname === "[::1]";
  const validScheme = parsed.protocol === "wss:" || (parsed.protocol === "ws:" && loopback);
  if (
    !validScheme ||
    parsed.pathname !== "/" ||
    parsed.search ||
    parsed.hash ||
    parsed.username ||
    parsed.password
  ) {
    throw new Error("Ожидается wss://host или loopback ws://host без пути, query и учётных данных");
  }
  return trimmed;
}

export function hexToKeyArray(hex: string): number[] {
  if (!isHex64(hex)) throw new Error("Ожидается 64 hex-символа для ключа");
  const out: number[] = [];
  for (let i = 0; i < 32; i++) {
    out.push(Number.parseInt(hex.slice(i * 2, i * 2 + 2), 16));
  }
  return out;
}

export function keyArrayToHex(bytes: readonly number[] | Uint8Array): string {
  if (bytes.length !== 32) throw new Error("Ключ должен содержать ровно 32 байта");
  return Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
}

/** Parses JSON invitation emitted by `akbuzat clients pair` or scanned from `clients.qr`. */
export function parsePeerInvitation(raw: unknown): PeerInvitation {
  const value = typeof raw === "string" ? JSON.parse(raw) : raw;
  const parsed = peerInvitationSchema.parse(value);
  const hub = validateHubUrl(parsed.hub);
  const pub = typeof parsed.public === "string" ? hexToKeyArray(parsed.public) : parsed.public;
  return {
    hub,
    route: parsed.route.toLowerCase(),
    public: pub,
  };
}

export function hubSocketUrl(
  invitation: Pick<PeerInvitation, "hub" | "route">,
  role: "join" | "listen",
): string {
  const hub = validateHubUrl(invitation.hub);
  if (!isHex64(invitation.route)) throw new Error("Некорректный route в приглашении");
  return `${hub}/v1/${role}/${invitation.route}`;
}

export function describeRpcError(code: number, fallback: string): string {
  switch (code) {
    case -32001:
      return "Нет прав на выполнение операции";
    case -32002:
      return "Не удалось запустить приложение";
    case -32004:
      return "Объект не найден или остановлен";
    case -32005:
      return "Достигнут лимит удержаний";
    case -32006:
      return "Требуется потоковое соединение";
    case -32008:
      return "Таймаут вызова сервиса";
    case -32009:
      return "Операция отменена";
    case -32010:
      return "Ошибка выполнения сервиса";
    case -32011:
      return "Операция с таким идентификатором уже выполняется";
    case -32012:
      return "Приглашение слишком велико для QR-кода";
    case -32601:
      return "Метод не найден";
    case -32602:
      return "Некорректные параметры запроса";
    default:
      return fallback;
  }
}

export const REMOTE_PERMISSION_TEMPLATES = [
  { group: "Приложения", prefix: "apps.get.", hint: "Видеть приложение и статус" },
  { group: "Приложения", prefix: "apps.start.", hint: "Запускать приложение" },
  { group: "Приложения", prefix: "apps.stop.", hint: "Останавливать приложение" },
  { group: "Прокси", prefix: "apps.proxy.", hint: "Открывать веб-приложение через E2E Proxy" },
  { group: "Сервисы", prefix: "services.", hint: "Вызывать сервисный метод (name.method)" },
  {
    group: "События",
    prefix: "events.subscribe.",
    hint: "Подписка (source.topic, например @operator.demo.done)",
  },
] as const;
