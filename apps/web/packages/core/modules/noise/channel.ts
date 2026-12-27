import { NoiseKKHandshake, NoiseTransport } from "./kk.ts";

export interface BinarySocketLike {
  binaryType: string;
  readonly bufferedAmount?: number;
  readonly readyState: number;
  send(data: Uint8Array | ArrayBuffer): void;
  close(code?: number, reason?: string): void;
  addEventListener(type: string, listener: (event: unknown) => void): void;
  removeEventListener(type: string, listener: (event: unknown) => void): void;
}

export type SocketFactory = (url: string) => BinarySocketLike;

const OPEN = 1;
const encoder = new TextEncoder();
const decoder = new TextDecoder();

async function toUint8Array(data: unknown): Promise<Uint8Array> {
  if (data instanceof Uint8Array) return data;
  if (data instanceof ArrayBuffer) return new Uint8Array(data);
  if (typeof Blob !== "undefined" && data instanceof Blob) {
    return new Uint8Array(await data.arrayBuffer());
  }
  if (ArrayBuffer.isView(data)) {
    return new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
  }
  throw new Error("Ожидался бинарный WebSocket-кадр");
}

function defaultSocketFactory(url: string): BinarySocketLike {
  return new WebSocket(url) as unknown as BinarySocketLike;
}

export class NoiseWebSocketChannel {
  private readonly ws: BinarySocketLike;
  private readonly transport: NoiseTransport;
  private readonly queue: Uint8Array[] = [];
  private readonly waiters: Array<{
    resolve: (data: Uint8Array) => void;
    reject: (error: Error) => void;
  }> = [];
  private closedError: Error | null = null;

  private constructor(ws: BinarySocketLike, transport: NoiseTransport) {
    this.ws = ws;
    this.transport = transport;
    ws.addEventListener("message", this.onMessage);
    ws.addEventListener("close", this.onClose);
    ws.addEventListener("error", this.onError);
  }

  static async connect(options: {
    url: string;
    localPrivateKey: Uint8Array;
    remotePublicKey: Uint8Array;
    initiator?: boolean;
    timeoutMs?: number;
    createSocket?: SocketFactory;
  }): Promise<NoiseWebSocketChannel> {
    const initiator = options.initiator ?? true;
    const timeoutMs = options.timeoutMs ?? 10_000;
    const ws = (options.createSocket ?? defaultSocketFactory)(options.url);
    ws.binaryType = "arraybuffer";

    const pending: Uint8Array[] = [];
    let waiter: { resolve: (data: Uint8Array) => void; reject: (error: Error) => void } | null =
      null;
    let earlyClose: Error | null = null;

    const fail = (err: Error) => {
      if (earlyClose) return;
      earlyClose = err;
      if (waiter) {
        const current = waiter;
        waiter = null;
        current.reject(err);
      }
    };

    const onHandshakeMessage = (event: unknown) => {
      const payload = (event as { data?: unknown }).data;
      void toUint8Array(payload).then(
        (bytes) => {
          if (waiter) {
            const current = waiter;
            waiter = null;
            current.resolve(bytes);
          } else {
            pending.push(bytes);
          }
        },
        (err) => fail(err instanceof Error ? err : new Error(String(err))),
      );
    };
    const onHandshakeClose = () => fail(new Error("Relay закрыл соединение во время рукопожатия"));
    const onHandshakeError = () => fail(new Error("Не удалось подключиться к Hub Relay"));

    ws.addEventListener("message", onHandshakeMessage);
    ws.addEventListener("close", onHandshakeClose);
    ws.addEventListener("error", onHandshakeError);

    const withTimeout = <T>(promise: Promise<T>, label: string): Promise<T> =>
      new Promise<T>((resolve, reject) => {
        const timer = setTimeout(() => reject(new Error(label)), timeoutMs);
        promise.then(
          (val) => {
            clearTimeout(timer);
            resolve(val);
          },
          (err) => {
            clearTimeout(timer);
            reject(err);
          },
        );
      });

    try {
      if (ws.readyState !== OPEN) {
        await withTimeout(
          new Promise<void>((resolve, reject) => {
            const onOpen = () => {
              ws.removeEventListener("open", onOpen);
              resolve();
            };
            const onFail = () => {
              ws.removeEventListener("open", onOpen);
              reject(earlyClose ?? new Error("Relay отклонил подключение"));
            };
            ws.addEventListener("open", onOpen);
            ws.addEventListener("close", onFail);
            ws.addEventListener("error", onFail);
          }),
          "Таймаут подключения к Hub Relay",
        );
      }

      const nextPacket = () => {
        const existing = pending.shift();
        if (existing) return Promise.resolve(existing);
        if (earlyClose) return Promise.reject(earlyClose);
        return withTimeout(
          new Promise<Uint8Array>((resolve, reject) => {
            waiter = { resolve, reject };
          }),
          "Таймаут рукопожатия Noise KK",
        );
      };

      const hs = new NoiseKKHandshake({
        initiator,
        localPrivateKey: options.localPrivateKey,
        remotePublicKey: options.remotePublicKey,
      });

      const order = initiator ? [true, false] : [false, true];
      for (const send of order) {
        if (send) {
          ws.send(hs.writeMessage());
        } else {
          const packet = await nextPacket();
          const payload = hs.readMessage(packet);
          if (payload.length !== 0) {
            throw new Error("Неожиданная полезная нагрузка в рукопожатии Noise KK");
          }
        }
      }

      ws.removeEventListener("message", onHandshakeMessage);
      ws.removeEventListener("close", onHandshakeClose);
      ws.removeEventListener("error", onHandshakeError);

      const channel = new NoiseWebSocketChannel(ws, hs.intoTransport());
      for (const extra of pending) channel.queue.push(extra);
      return channel;
    } catch (error) {
      ws.removeEventListener("message", onHandshakeMessage);
      ws.removeEventListener("close", onHandshakeClose);
      ws.removeEventListener("error", onHandshakeError);
      try {
        ws.close();
      } catch {
        /* ignore close errors */
      }
      throw error;
    }
  }

  private readonly onMessage = (event: unknown): void => {
    const payload = (event as { data?: unknown }).data;
    void toUint8Array(payload).then(
      (bytes) => {
        const next = this.waiters.shift();
        if (next) next.resolve(bytes);
        else this.queue.push(bytes);
      },
      (err) => this.fail(err instanceof Error ? err : new Error(String(err))),
    );
  };

  private readonly onClose = (): void => {
    this.fail(new Error("Соединение Noise-канала закрыто"));
  };

  private readonly onError = (): void => {
    this.fail(new Error("Ошибка WebSocket-соединения Noise-канала"));
  };

  private fail(error: Error): void {
    if (this.closedError) return;
    this.closedError = error;
    while (this.waiters.length) {
      this.waiters.shift()!.reject(error);
    }
  }

  get bufferedAmount(): number {
    return this.ws.bufferedAmount ?? 0;
  }

  sendRaw(bytes: Uint8Array): void {
    if (this.closedError) throw this.closedError;
    const encrypted = this.transport.encrypt(bytes);
    this.ws.send(encrypted);
  }

  async recvRaw(timeoutMs = 60_000): Promise<Uint8Array> {
    const encrypted = await this.nextRawPacket(timeoutMs);
    return this.transport.decrypt(encrypted);
  }

  sendJson(value: unknown): void {
    const raw = encoder.encode(JSON.stringify(value));
    this.sendRaw(raw);
  }

  async recvJson<T = unknown>(timeoutMs = 60_000): Promise<T> {
    const decrypted = await this.recvRaw(timeoutMs);
    return JSON.parse(decoder.decode(decrypted)) as T;
  }

  private nextRawPacket(timeoutMs: number): Promise<Uint8Array> {
    const buffered = this.queue.shift();
    if (buffered) return Promise.resolve(buffered);
    if (this.closedError) return Promise.reject(this.closedError);
    return new Promise<Uint8Array>((resolve, reject) => {
      const entry = {
        resolve: (data: Uint8Array) => {
          clearTimeout(timer);
          resolve(data);
        },
        reject: (err: Error) => {
          clearTimeout(timer);
          reject(err);
        },
      };
      const timer = setTimeout(() => {
        const idx = this.waiters.indexOf(entry);
        if (idx >= 0) this.waiters.splice(idx, 1);
        reject(new Error("Таймаут ожидания ответа по Noise-каналу"));
      }, timeoutMs);
      this.waiters.push(entry);
    });
  }

  close(): void {
    this.ws.removeEventListener("message", this.onMessage);
    this.ws.removeEventListener("close", this.onClose);
    this.ws.removeEventListener("error", this.onError);
    this.fail(new Error("Соединение закрыто клиентом"));
    try {
      this.ws.close();
    } catch {
      /* ignore */
    }
  }
}
