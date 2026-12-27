import { NoiseWebSocketChannel, type SocketFactory } from "./channel.ts";
import {
  type MuxHttpRequest,
  type MuxHttpResponse,
  type MuxWsHandle,
  type MuxWsHandlers,
  type MuxWsOpenRequest,
} from "./mux-frame.ts";
import { MuxNoiseSession } from "./mux.ts";

export type TunnelState = "idle" | "connecting" | "connected" | "reconnecting" | "error";

export interface TunnelStatusSnapshot {
  state: TunnelState;
  latencyMs: number | null;
  lastError: string | null;
}

export interface ReconnectingMuxOptions {
  url: string;
  localPrivateKey: Uint8Array;
  remotePublicKey: Uint8Array;
  createSocket?: SocketFactory;
  timeoutMs?: number;
  retries?: number;
  retryDelayMs?: number;
  keepaliveMs?: number;
  autoReconnect?: boolean;
  expiresAtMs?: number;
  onStatus?: (status: TunnelStatusSnapshot) => void;
}

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

/**
 * Maintains a persistent, auto-reconnecting v2 multiplexed Noise KK session over Hub.
 */
export class ReconnectingMuxClient {
  private readonly options: ReconnectingMuxOptions;
  private session: MuxNoiseSession | null = null;
  private connecting: Promise<MuxNoiseSession> | null = null;
  private reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  private reconnectBackoffMs = 1_000;
  private status: TunnelStatusSnapshot = {
    state: "idle",
    latencyMs: null,
    lastError: null,
  };
  private disposed = false;
  private expiryTimer?: ReturnType<typeof setTimeout>;

  constructor(options: ReconnectingMuxOptions) {
    this.options = options;
    if (options.expiresAtMs && options.expiresAtMs > Date.now()) {
      this.expiryTimer = setTimeout(() => this.close(), options.expiresAtMs - Date.now());
    }
  }

  private checkActive(): void {
    if (this.options.expiresAtMs && Date.now() >= this.options.expiresAtMs) {
      this.close();
      throw new Error("Сессия E2E-прокси истекла");
    }
    if (this.disposed) throw new Error("Клиент туннеля остановлен");
  }

  getStatus(): TunnelStatusSnapshot {
    return { ...this.status };
  }

  private emitStatus(patch: Partial<TunnelStatusSnapshot>): void {
    this.status = { ...this.status, ...patch };
    this.options.onStatus?.(this.getStatus());
  }

  private clearReconnectTimer(): void {
    if (this.reconnectTimer !== null) {
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
  }

  private scheduleReconnect(): void {
    if (this.disposed || this.options.autoReconnect === false) return;
    if (this.reconnectTimer !== null || this.connecting) return;
    const delay = this.reconnectBackoffMs;
    this.reconnectBackoffMs = Math.min(this.reconnectBackoffMs * 2, 15_000);
    this.reconnectTimer = setTimeout(() => {
      this.reconnectTimer = null;
      if (this.disposed) return;
      void this.ensureConnected().catch(() => {
        if (!this.disposed) this.scheduleReconnect();
      });
    }, delay);
  }

  async ensureConnected(): Promise<MuxNoiseSession> {
    this.checkActive();
    if (this.session && !this.session.isClosed) return this.session;
    if (this.connecting) return await this.connecting;

    this.clearReconnectTimer();
    this.emitStatus({
      state: this.status.state === "idle" ? "connecting" : "reconnecting",
      lastError: null,
    });

    const connectTask = this.connectWithRetry();
    this.connecting = connectTask;
    try {
      const session = await connectTask;
      if (this.disposed) {
        session.close();
        throw new Error("Клиент туннеля остановлен");
      }
      this.session = session;
      this.reconnectBackoffMs = 1_000;
      this.emitStatus({ state: "connected", lastError: null });
      return session;
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      this.emitStatus({ state: "error", lastError: message });
      throw err;
    } finally {
      if (this.connecting === connectTask) {
        this.connecting = null;
      }
    }
  }

  private async connectWithRetry(): Promise<MuxNoiseSession> {
    const retries = this.options.retries ?? 15;
    const retryDelayMs = this.options.retryDelayMs ?? 120;
    let lastError: unknown;
    for (let attempt = 0; attempt <= retries; attempt++) {
      this.checkActive();
      try {
        const channel = await NoiseWebSocketChannel.connect({
          url: this.options.url,
          localPrivateKey: this.options.localPrivateKey,
          remotePublicKey: this.options.remotePublicKey,
          initiator: true,
          timeoutMs: this.options.timeoutMs ?? 10_000,
          createSocket: this.options.createSocket,
        });
        let sessionRef: MuxNoiseSession | null = null;
        sessionRef = new MuxNoiseSession(channel, {
          keepaliveMs: this.options.keepaliveMs ?? 20_000,
          onLatency: (ms) => this.emitStatus({ latencyMs: ms }),
          onClose: (reason) => {
            if (this.session === sessionRef) {
              this.session = null;
            }
            if (!this.disposed) {
              this.emitStatus({ state: "reconnecting", lastError: reason });
              this.scheduleReconnect();
            }
          },
        });
        return sessionRef;
      } catch (err) {
        lastError = err;
        if (attempt < retries) {
          await sleep(retryDelayMs);
        }
      }
    }
    throw lastError instanceof Error ? lastError : new Error(String(lastError));
  }

  async callRpc<T = unknown>(
    method: string,
    params: Record<string, unknown> = {},
    timeoutMs = 60_000,
  ): Promise<T> {
    const session = await this.ensureConnected();
    return await session.requestRpc<T>(method, params, timeoutMs);
  }

  async subscribeRpc(
    params: { topic: string; source?: string },
    handlers: { onEvent: (payload: unknown) => void; onClose?: (reason?: string) => void },
  ): Promise<{ reply: unknown; close(): void }> {
    const session = await this.ensureConnected();
    return await session.subscribeRpc(params, handlers);
  }

  async proxyHttp(req: MuxHttpRequest): Promise<MuxHttpResponse> {
    const { signal } = req;
    signal?.throwIfAborted();
    const connecting = this.ensureConnected();
    if (!signal) return (await connecting).proxyHttp(req);
    // Cancelling one fetch must not tear down a shared connection attempt.
    let abort: () => void;
    const cancelled = new Promise<never>((_, reject) => {
      abort = () => reject(signal.reason);
      signal.addEventListener("abort", abort, { once: true });
    });
    try {
      const session = await Promise.race([connecting, cancelled]);
      return session.proxyHttp(req);
    } finally {
      signal.removeEventListener("abort", abort!);
    }
  }

  async openWs(req: MuxWsOpenRequest, handlers: MuxWsHandlers): Promise<MuxWsHandle> {
    const session = await this.ensureConnected();
    return await session.openWs(req, handlers);
  }

  reconnect(): void {
    if (this.disposed) return;
    this.clearReconnectTimer();
    this.reconnectBackoffMs = 1_000;
    const prev = this.session;
    this.session = null;
    prev?.close();
    void this.ensureConnected().catch(() => {
      if (!this.disposed) this.scheduleReconnect();
    });
  }

  close(): void {
    if (this.disposed) return;
    this.disposed = true;
    clearTimeout(this.expiryTimer);
    this.clearReconnectTimer();
    const prev = this.session;
    this.session = null;
    prev?.close();
    this.emitStatus({ state: "idle", latencyMs: null });
  }
}
