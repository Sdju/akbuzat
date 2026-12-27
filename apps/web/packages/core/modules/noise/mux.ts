import { NoiseWebSocketChannel } from "./channel.ts";
import {
  FLAG_FIN,
  FrameKind,
  decodeMuxFrame,
  encodeMuxFrame,
  type FrameKindValue,
  type MuxFrame,
  type MuxHttpRequest,
  type MuxHttpResponse,
  type MuxWsHandle,
  type MuxWsHandlers,
  type MuxWsOpenRequest,
} from "./mux-frame.ts";
import { MuxStreamManager, type FrameSink } from "./mux-streams.ts";

const encoder = new TextEncoder();
const decoder = new TextDecoder();
const EMPTY = new Uint8Array(0);

export class MuxNoiseSession implements FrameSink {
  private readonly channel: NoiseWebSocketChannel;
  private readonly streams: MuxStreamManager;
  private readonly rpcPending = new Map<
    number,
    { resolve: (value: unknown) => void; reject: (err: Error) => void }
  >();
  private readonly rpcSubs = new Map<
    number,
    { onEvent: (payload: unknown) => void; onClose?: (reason?: string) => void }
  >();
  private readonly onCloseCallback?: (reason: string) => void;
  private readonly onLatencyCallback?: (ms: number) => void;
  private nextStreamId = 1;
  private closed = false;
  private pingTimer: ReturnType<typeof setInterval> | null = null;
  private pendingPingSentAt: number | null = null;

  constructor(
    channel: NoiseWebSocketChannel,
    options?: {
      keepaliveMs?: number;
      onClose?: (reason: string) => void;
      onLatency?: (ms: number) => void;
    },
  ) {
    this.channel = channel;
    this.streams = new MuxStreamManager(this);
    this.onCloseCallback = options?.onClose;
    this.onLatencyCallback = options?.onLatency;
    this.sendPing();
    const keepaliveMs = options?.keepaliveMs ?? 20_000;
    if (keepaliveMs > 0) {
      this.pingTimer = setInterval(() => {
        if (this.closed) return;
        if (this.pendingPingSentAt !== null && Date.now() - this.pendingPingSentAt > 15_000) {
          this.handleDisconnect("Таймаут keepalive-проверки Hub");
          return;
        }
        this.sendPing();
      }, keepaliveMs);
    }
    void this.readLoop();
  }

  get isClosed(): boolean {
    return this.closed;
  }

  get bufferedAmount(): number {
    return this.channel.bufferedAmount;
  }

  allocId(): number {
    const id = this.nextStreamId;
    this.nextStreamId = this.nextStreamId >= 0x7fff_ffff ? 1 : this.nextStreamId + 1;
    return id;
  }

  sendFrame(kind: FrameKindValue, streamId: number, payload: Uint8Array, flags = FLAG_FIN): void {
    if (this.closed) throw new Error("Соединение с Hub закрыто");
    this.channel.sendRaw(encodeMuxFrame({ kind, streamId, flags, payload }));
  }

  sendJsonFrame(kind: FrameKindValue, streamId: number, data: unknown): void {
    this.sendFrame(kind, streamId, encoder.encode(JSON.stringify(data)));
  }

  trySendFrame(kind: FrameKindValue, streamId: number, payload: Uint8Array): void {
    if (this.closed) return;
    try {
      this.sendFrame(kind, streamId, payload);
    } catch {
      /* ignore write errors on teardown */
    }
  }

  private sendPing(): void {
    if (this.closed) return;
    try {
      this.pendingPingSentAt = Date.now();
      const buf = new Uint8Array(8);
      new DataView(buf.buffer).setFloat64(0, this.pendingPingSentAt, false);
      this.sendFrame(FrameKind.Ping, 0, buf);
    } catch (err) {
      this.handleDisconnect(err instanceof Error ? err.message : String(err));
    }
  }

  private async readLoop(): Promise<void> {
    try {
      while (!this.closed) {
        const frame = decodeMuxFrame(await this.channel.recvRaw(95_000));
        this.dispatchFrame(frame);
      }
    } catch (err) {
      this.handleDisconnect(err instanceof Error ? err.message : String(err));
    }
  }

  private dispatchFrame(frame: MuxFrame): void {
    switch (frame.kind) {
      case FrameKind.Ping:
        this.sendFrame(FrameKind.Pong, 0, frame.payload);
        return;
      case FrameKind.Pong:
        if (this.pendingPingSentAt !== null) {
          const rtt = Math.max(0, Date.now() - this.pendingPingSentAt);
          this.pendingPingSentAt = null;
          this.onLatencyCallback?.(rtt);
        }
        return;
      case FrameKind.RpcRes:
        this.onRpcRes(frame);
        return;
      case FrameKind.RpcEvent:
        this.onRpcEvent(frame);
        return;
      case FrameKind.HttpResHead:
      case FrameKind.HttpResBody:
      case FrameKind.HttpResEnd:
      case FrameKind.HttpAbort:
        this.streams.onHttpFrame(frame);
        return;
      case FrameKind.WsOpenOk:
      case FrameKind.WsText:
      case FrameKind.WsBinary:
      case FrameKind.WsClose:
        this.streams.onWsFrame(frame);
        return;
      default:
        return;
    }
  }

  private onRpcRes(frame: MuxFrame): void {
    const pending = this.rpcPending.get(frame.streamId);
    if (!pending) return;
    this.rpcPending.delete(frame.streamId);
    try {
      pending.resolve(JSON.parse(decoder.decode(frame.payload)));
    } catch (err) {
      pending.reject(err instanceof Error ? err : new Error(String(err)));
    }
  }

  private onRpcEvent(frame: MuxFrame): void {
    const sub = this.rpcSubs.get(frame.streamId);
    if (!sub) return;
    try {
      sub.onEvent(JSON.parse(decoder.decode(frame.payload)));
    } catch {
      /* ignore malformed event */
    }
  }

  requestRpc<T = unknown>(
    method: string,
    params: Record<string, unknown> = {},
    timeoutMs = 60_000,
  ): Promise<T> {
    if (this.closed) return Promise.reject(new Error("Соединение с Hub закрыто"));
    const streamId = this.allocId();
    return new Promise<T>((resolve, reject) => {
      const timer = setTimeout(() => {
        this.rpcPending.delete(streamId);
        reject(new Error("Таймаут RPC-запроса через Hub"));
      }, timeoutMs);
      this.rpcPending.set(streamId, {
        resolve: (val) => {
          clearTimeout(timer);
          resolve(val as T);
        },
        reject: (err) => {
          clearTimeout(timer);
          reject(err);
        },
      });
      try {
        this.sendJsonFrame(FrameKind.RpcReq, streamId, { jsonrpc: "2.0", id: 1, method, params });
      } catch (err) {
        clearTimeout(timer);
        this.rpcPending.delete(streamId);
        reject(err instanceof Error ? err : new Error(String(err)));
      }
    });
  }

  async subscribeRpc(
    params: { topic: string; source?: string },
    handlers: { onEvent: (payload: unknown) => void; onClose?: (reason?: string) => void },
  ): Promise<{ reply: unknown; close(): void }> {
    if (this.closed) throw new Error("Соединение с Hub закрыто");
    const streamId = this.allocId();
    this.rpcSubs.set(streamId, handlers);
    try {
      const reply = await new Promise<unknown>((resolve, reject) => {
        const timer = setTimeout(() => {
          this.rpcPending.delete(streamId);
          reject(new Error("Таймаут подписки на события"));
        }, 15_000);
        this.rpcPending.set(streamId, {
          resolve: (val) => {
            clearTimeout(timer);
            resolve(val);
          },
          reject: (err) => {
            clearTimeout(timer);
            reject(err);
          },
        });
        this.sendJsonFrame(FrameKind.RpcReq, streamId, {
          jsonrpc: "2.0",
          id: 1,
          method: "events.subscribe",
          params,
        });
      });
      return {
        reply,
        close: () => {
          this.rpcSubs.delete(streamId);
          this.trySendFrame(FrameKind.RpcClose, streamId, EMPTY);
        },
      };
    } catch (err) {
      this.rpcSubs.delete(streamId);
      throw err;
    }
  }

  proxyHttp(req: MuxHttpRequest): Promise<MuxHttpResponse> {
    return this.streams.proxyHttp(req);
  }

  openWs(req: MuxWsOpenRequest, handlers: MuxWsHandlers): Promise<MuxWsHandle> {
    return this.streams.openWs(req, handlers);
  }

  private handleDisconnect(reason: string): void {
    if (this.closed) return;
    this.closed = true;
    if (this.pingTimer) {
      clearInterval(this.pingTimer);
      this.pingTimer = null;
    }
    const err = new Error(reason);
    for (const p of this.rpcPending.values()) p.reject(err);
    this.rpcPending.clear();
    for (const sub of this.rpcSubs.values()) sub.onClose?.(reason);
    this.rpcSubs.clear();
    this.streams.failAll(reason);
    this.channel.close();
    this.onCloseCallback?.(reason);
  }

  close(): void {
    this.handleDisconnect("Соединение закрыто клиентом");
  }
}
