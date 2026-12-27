import { concatBytes } from "./hex.ts";
import {
  DEFAULT_CHUNK_SIZE,
  FLAG_FIN,
  FrameKind,
  type FrameKindValue,
  type MuxFrame,
  type MuxHttpRequest,
  type MuxHttpResponse,
  type MuxWsHandle,
  type MuxWsHandlers,
  type MuxWsOpenRequest,
} from "./mux-frame.ts";

const encoder = new TextEncoder();
const decoder = new TextDecoder();
const EMPTY = new Uint8Array(0);

export class ProxyBodyTooLargeError extends Error {}

export interface FrameSink {
  readonly bufferedAmount?: number;
  readonly isClosed: boolean;
  allocId(): number;
  sendFrame(kind: FrameKindValue, streamId: number, payload: Uint8Array, flags?: number): void;
  sendJsonFrame(kind: FrameKindValue, streamId: number, data: unknown): void;
  trySendFrame(kind: FrameKindValue, streamId: number, payload: Uint8Array): void;
}

interface HttpPendingStream {
  cleanup(): void;
  resolveHead: (res: MuxHttpResponse) => void;
  rejectHead: (err: Error) => void;
  headResolved: boolean;
  controller: ReadableStreamDefaultController<Uint8Array> | null;
}

interface WsPendingStream {
  resolveOpen?: (protocol: string | null) => void;
  rejectOpen?: (err: Error) => void;
  handlers: MuxWsHandlers;
  textChunks: Uint8Array[];
  binChunks: Uint8Array[];
}

export class MuxStreamManager {
  private readonly sink: FrameSink;
  private readonly httpStreams = new Map<number, HttpPendingStream>();
  private readonly wsStreams = new Map<number, WsPendingStream>();

  constructor(sink: FrameSink) {
    this.sink = sink;
  }

  private removeHttp(id: number) {
    const stream = this.httpStreams.get(id);
    this.httpStreams.delete(id);
    stream?.cleanup();
    return stream;
  }

  private abortHttp(id: number, error: Error) {
    const stream = this.removeHttp(id);
    if (!stream) return;
    this.sink.trySendFrame(FrameKind.HttpAbort, id, EMPTY);
    if (stream.headResolved) stream.controller?.error(error);
    else stream.rejectHead(error);
  }

  onHttpFrame(frame: MuxFrame): void {
    const stream = this.httpStreams.get(frame.streamId);
    if (!stream) return;
    if (frame.kind === FrameKind.HttpResHead) {
      if (stream.headResolved) return;
      try {
        const meta = JSON.parse(decoder.decode(frame.payload)) as {
          status: number;
          headers?: Array<[string, string]>;
        };
        const sid = frame.streamId;
        const body = new ReadableStream<Uint8Array>({
          start: (controller) => {
            stream.controller = controller;
          },
          cancel: () => {
            this.removeHttp(sid);
            this.sink.trySendFrame(FrameKind.HttpAbort, sid, EMPTY);
          },
        });
        stream.headResolved = true;
        stream.resolveHead({
          status: meta.status,
          headers: meta.headers ?? [],
          body,
          abort: () => this.abortHttp(sid, new Error("Запрос отменён")),
        });
      } catch (err) {
        this.removeHttp(frame.streamId);
        stream.rejectHead(err instanceof Error ? err : new Error(String(err)));
      }
      return;
    }
    if (frame.kind === FrameKind.HttpResBody) {
      if (stream.controller && frame.payload.length) {
        stream.controller.enqueue(new Uint8Array(frame.payload));
      }
      return;
    }
    this.removeHttp(frame.streamId);
    if (frame.kind === FrameKind.HttpResEnd) {
      try {
        stream.controller?.close();
      } catch {
        /* ignore */
      }
      return;
    }
    const msg = frame.payload.length ? decoder.decode(frame.payload) : "Прокси прервал ответ";
    if (!stream.headResolved) stream.rejectHead(new Error(msg));
    else {
      try {
        stream.controller?.error(new Error(msg));
      } catch {
        /* ignore */
      }
    }
  }

  onWsFrame(frame: MuxFrame): void {
    const ws = this.wsStreams.get(frame.streamId);
    if (!ws) return;
    if (frame.kind === FrameKind.WsOpenOk && ws.resolveOpen) {
      const meta = JSON.parse(decoder.decode(frame.payload)) as { protocol?: string | null };
      const resolve = ws.resolveOpen;
      ws.resolveOpen = undefined;
      ws.rejectOpen = undefined;
      resolve(meta.protocol ?? null);
      return;
    }
    if (frame.kind === FrameKind.WsText) {
      ws.textChunks.push(new Uint8Array(frame.payload));
      if ((frame.flags & FLAG_FIN) !== 0) {
        const merged =
          ws.textChunks.length === 1 ? ws.textChunks[0]! : concatBytes(...ws.textChunks);
        ws.textChunks.length = 0;
        ws.handlers.onText(decoder.decode(merged));
      }
      return;
    }
    if (frame.kind === FrameKind.WsBinary) {
      ws.binChunks.push(new Uint8Array(frame.payload));
      if ((frame.flags & FLAG_FIN) !== 0) {
        const merged = ws.binChunks.length === 1 ? ws.binChunks[0]! : concatBytes(...ws.binChunks);
        ws.binChunks.length = 0;
        ws.handlers.onBinary(merged);
      }
      return;
    }
    if (frame.kind === FrameKind.WsClose) {
      this.wsStreams.delete(frame.streamId);
      let code = 1000;
      let reason = "";
      if (frame.payload.length) {
        try {
          const parsed = JSON.parse(decoder.decode(frame.payload)) as {
            code?: number;
            reason?: string;
          };
          if (typeof parsed.code === "number") code = parsed.code;
          if (typeof parsed.reason === "string") reason = parsed.reason;
        } catch {
          /* ignore */
        }
      }
      if (ws.rejectOpen) ws.rejectOpen(new Error(reason || `WebSocket закрыт (${code})`));
      else ws.handlers.onClose(code, reason);
    }
  }

  async proxyHttp(req: MuxHttpRequest): Promise<MuxHttpResponse> {
    if (this.sink.isClosed) throw new Error("Соединение с Hub закрыто");
    req.signal?.throwIfAborted();
    const streamId = this.sink.allocId();
    const reader = req.body instanceof ReadableStream ? req.body.getReader() : null;
    const abort = () => this.abortHttp(streamId, req.signal!.reason);
    return new Promise<MuxHttpResponse>((resolve, reject) => {
      const timer = setTimeout(() => {
        this.abortHttp(streamId, new Error("Таймаут ответа проксируемого приложения"));
      }, 65_000);
      this.httpStreams.set(streamId, {
        cleanup() {
          clearTimeout(timer);
          req.signal?.removeEventListener("abort", abort);
          if (reader) void reader.cancel().catch(() => {});
        },
        resolveHead(res) {
          clearTimeout(timer);
          resolve(res);
        },
        rejectHead: reject,
        headResolved: false,
        controller: null,
      });
      req.signal?.addEventListener("abort", abort, { once: true });
      try {
        this.sink.sendJsonFrame(FrameKind.HttpReqHead, streamId, {
          app: req.app,
          method: req.method,
          path: req.path,
          headers: req.headers,
          hasBody: Boolean(req.body),
          useCookies: req.useCookies,
        });
        if (req.body) void this.streamRequestBody(streamId, reader ?? (req.body as Uint8Array));
      } catch (error) {
        this.removeHttp(streamId);
        reject(error);
      }
    });
  }

  private async streamRequestBody(
    streamId: number,
    body: ReadableStreamDefaultReader<Uint8Array> | Uint8Array,
  ): Promise<void> {
    let total = 0;
    try {
      while (this.httpStreams.has(streamId)) {
        const bytes = body instanceof Uint8Array ? body : (await body.read()).value;
        if (!this.httpStreams.has(streamId)) return;
        if (!bytes) break;
        total += bytes.length;
        if (total > 32 * 1024 * 1024) {
          throw new ProxyBodyTooLargeError("Размер запроса превышает 32 МиБ");
        }
        for (let off = 0; off < bytes.length; off += DEFAULT_CHUNK_SIZE) {
          while ((this.sink.bufferedAmount ?? 0) > 512 * 1024) {
            await new Promise((resolve) => setTimeout(resolve, 10));
            if (!this.httpStreams.has(streamId)) return;
          }
          this.sink.sendFrame(
            FrameKind.HttpReqBody,
            streamId,
            bytes.subarray(off, off + DEFAULT_CHUNK_SIZE),
          );
        }
        if (body instanceof Uint8Array) break;
      }
      if (this.httpStreams.has(streamId))
        this.sink.sendFrame(FrameKind.HttpReqEnd, streamId, EMPTY);
    } catch (err) {
      this.abortHttp(streamId, err instanceof Error ? err : new Error(String(err)));
    }
  }

  async openWs(req: MuxWsOpenRequest, handlers: MuxWsHandlers): Promise<MuxWsHandle> {
    if (this.sink.isClosed) throw new Error("Соединение с Hub закрыто");
    const streamId = this.sink.allocId();
    const protocol = await new Promise<string | null>((resolveOpen, rejectOpen) => {
      const timer = setTimeout(() => {
        this.wsStreams.delete(streamId);
        rejectOpen(new Error("Таймаут открытия WebSocket через Hub"));
      }, 15_000);
      this.wsStreams.set(streamId, {
        resolveOpen: (p) => {
          clearTimeout(timer);
          resolveOpen(p);
        },
        rejectOpen: (e) => {
          clearTimeout(timer);
          rejectOpen(e);
        },
        handlers,
        textChunks: [],
        binChunks: [],
      });
      try {
        this.sink.sendJsonFrame(FrameKind.WsOpen, streamId, {
          app: req.app,
          path: req.path,
          headers: req.headers ?? [],
          protocols: req.protocols ?? [],
        });
      } catch (err) {
        clearTimeout(timer);
        this.wsStreams.delete(streamId);
        rejectOpen(err instanceof Error ? err : new Error(String(err)));
      }
    });
    const sendFragmented = (kind: FrameKindValue, bytes: Uint8Array) => {
      if (!bytes.length) {
        this.sink.sendFrame(kind, streamId, EMPTY, FLAG_FIN);
        return;
      }
      for (let off = 0; off < bytes.length; off += DEFAULT_CHUNK_SIZE) {
        const end = Math.min(off + DEFAULT_CHUNK_SIZE, bytes.length);
        this.sink.sendFrame(
          kind,
          streamId,
          bytes.subarray(off, end),
          end === bytes.length ? FLAG_FIN : 0,
        );
      }
    };
    return {
      protocol,
      sendText: (text: string) => sendFragmented(FrameKind.WsText, encoder.encode(text)),
      sendBinary: (data: Uint8Array) => sendFragmented(FrameKind.WsBinary, data),
      close: (code = 1000, reason = "") => {
        this.wsStreams.delete(streamId);
        if (!this.sink.isClosed) {
          try {
            this.sink.sendJsonFrame(FrameKind.WsClose, streamId, { code, reason });
          } catch {
            /* ignore */
          }
        }
      },
    };
  }

  failAll(reason: string): void {
    const err = new Error(reason);
    for (const http of this.httpStreams.values()) {
      http.cleanup();
      if (!http.headResolved) http.rejectHead(err);
      else {
        try {
          http.controller?.error(err);
        } catch {
          /* ignore */
        }
      }
    }
    this.httpStreams.clear();
    for (const ws of this.wsStreams.values()) {
      if (ws.rejectOpen) ws.rejectOpen(err);
      else ws.handlers.onClose(1006, reason);
    }
    this.wsStreams.clear();
  }
}
