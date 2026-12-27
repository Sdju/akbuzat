import { expect, it, vi } from "vite-plus/test";
import { FrameKind, ReconnectingMuxClient } from "../modules/noise/index.ts";
import { MuxStreamManager, ProxyBodyTooLargeError } from "../modules/noise/mux-streams.ts";
import { proxyHtmlStream } from "../modules/protocol/index.ts";

function setup() {
  const sink = {
    allocId: () => 1,
    isClosed: false,
    bufferedAmount: 0,
    sendFrame: vi.fn(),
    trySendFrame: vi.fn(),
    sendJsonFrame: vi.fn(),
  };
  const controller = new AbortController();
  const request = {
    app: "test",
    method: "POST",
    path: "/",
    headers: [],
    signal: controller.signal,
  };
  return { sink, controller, request, mux: new MuxStreamManager(sink) };
}

it("skips cancelled requests and rejects pending uploads immediately", async () => {
  const { sink, controller, request, mux } = setup();
  const cancel = vi.fn();
  const pending = mux.proxyHttp({ ...request, body: new ReadableStream({ cancel }) });
  controller.abort();
  await expect(pending).rejects.toMatchObject({ name: "AbortError" });
  expect(cancel).toHaveBeenCalledOnce();
  expect(sink.trySendFrame).toHaveBeenCalledWith(FrameKind.HttpAbort, 1, expect.any(Uint8Array));
  await expect(mux.proxyHttp(request)).rejects.toMatchObject({ name: "AbortError" });
  expect(sink.sendJsonFrame).toHaveBeenCalledOnce();
  expect(sink.sendFrame).not.toHaveBeenCalled();
});

it("aborts an already open response body", async () => {
  const { controller, request, mux } = setup();
  const pending = mux.proxyHttp(request);
  mux.onHttpFrame({
    kind: FrameKind.HttpResHead,
    streamId: 1,
    flags: 0,
    payload: new TextEncoder().encode('{"status":200}'),
  });
  const read = (await pending).body.getReader().read();
  controller.abort();
  await expect(read).rejects.toMatchObject({ name: "AbortError" });
});

it("stops reading an oversized upload without sending an end frame", async () => {
  const { sink, request, mux } = setup();
  const chunk = new Uint8Array(1024 * 1024);
  const body = new ReadableStream<Uint8Array>({
    pull(c) {
      c.enqueue(chunk);
    },
  });
  await expect(mux.proxyHttp({ ...request, body })).rejects.toBeInstanceOf(ProxyBodyTooLargeError);
  expect(sink.sendFrame.mock.calls.every(([kind]) => kind === FrameKind.HttpReqBody)).toBe(true);
});

it("stops retries when the grant expires", async () => {
  vi.useFakeTimers();
  try {
    const createSocket = vi.fn(() => {
      throw new Error("offline");
    });
    const client = new ReconnectingMuxClient({
      url: "ws://localhost",
      localPrivateKey: new Uint8Array(32),
      remotePublicKey: new Uint8Array(32),
      createSocket,
      expiresAtMs: Date.now() + 50,
      retryDelayMs: 100,
    });
    const result = expect(client.ensureConnected()).rejects.toThrow("истекла");
    await vi.advanceTimersByTimeAsync(1000);
    await result;
    expect(createSocket).toHaveBeenCalledOnce();
  } finally {
    vi.useRealTimers();
  }
});

it("injects the shim in large compressed HTML without changing Unicode text", async () => {
  const text = "Ё".repeat(2200000);
  const html = "<head></head>" + text;
  const headers = new Headers({ "content-encoding": "gzip", "content-length": "42" });
  const stream = new Blob([html]).stream().pipeThrough(new CompressionStream("gzip"));
  const result = await new Response(proxyHtmlStream(stream, headers)).text();
  expect(result.startsWith('<head><script src="/_akbuzat/ws-shim.js"></script></head>')).toBe(true);
  expect(result.endsWith(text)).toBe(true);
  expect([...headers]).toEqual([]);
});
