/* Akbuzat E2E WebSocket proxy shim — tunnels same-origin WebSockets through subdomain Service Worker Noise KK. */
(() => {
  if (typeof window === "undefined" || !("serviceWorker" in navigator)) {
    return;
  }

  const NativeWebSocket = window.WebSocket;

  function resolveProxyUrl(rawUrl) {
    try {
      const parsed = new URL(String(rawUrl), window.location.href);
      if (parsed.protocol === "https:") parsed.protocol = "wss:";
      if (parsed.protocol === "http:") parsed.protocol = "ws:";
      if (parsed.protocol !== "ws:" && parsed.protocol !== "wss:") return null;
      if (parsed.host !== window.location.host) return null;
      return parsed;
    } catch {
      return null;
    }
  }

  class AkbuzatProxiedWebSocket extends EventTarget {
    static CONNECTING = 0;
    static OPEN = 1;
    static CLOSING = 2;
    static CLOSED = 3;

    CONNECTING = 0;
    OPEN = 1;
    CLOSING = 2;
    CLOSED = 3;

    readyState = 0;
    bufferedAmount = 0;
    extensions = "";
    protocol = "";
    binaryType = "blob";
    onopen = null;
    onmessage = null;
    onerror = null;
    onclose = null;

    #port = null;
    #queue = [];
    #sendChain = Promise.resolve();

    constructor(url, protocols) {
      super();
      this.url = url.href;
      const protoList = Array.isArray(protocols)
        ? protocols.map(String)
        : protocols
          ? [String(protocols)]
          : [];
      void this.#connect(url.pathname + url.search, protoList);
    }

    async #connect(upstreamPath, protoList) {
      try {
        const reg = await navigator.serviceWorker.ready;
        const worker = navigator.serviceWorker.controller || reg.active;
        if (!worker) throw new Error("Service Worker не активен");

        const channel = new MessageChannel();
        this.#port = channel.port1;
        this.#port.onmessage = (ev) => this.#onPortMessage(ev.data);
        this.#port.start();

        worker.postMessage(
          {
            type: "akbuzat:ws-open",
            path: upstreamPath,
            protocols: protoList,
          },
          [channel.port2],
        );
      } catch (err) {
        this.#emitEvent("error", new Event("error"));
        this.#finishClose(1006, err instanceof Error ? err.message : String(err));
      }
    }

    #emitEvent(kind, event) {
      // Dispatch first so `event.target` and `event.currentTarget` are populated for `on*` handlers.
      this.dispatchEvent(event);
      const handler = this[`on${kind}`];
      if (typeof handler === "function") {
        handler.call(this, event);
      }
    }

    #onPortMessage(msg) {
      if (!msg || typeof msg !== "object") return;
      if (msg.type === "open") {
        if (this.readyState !== 0) return;
        this.protocol = msg.protocol || "";
        this.readyState = 1;
        this.#emitEvent("open", new Event("open"));
        while (this.#queue.length && this.readyState === 1) {
          this.#enqueueSend(this.#queue.shift());
        }
        return;
      }
      if (msg.type === "text") {
        if (this.readyState !== 1) return;
        this.#emitEvent("message", new MessageEvent("message", { data: msg.data }));
        return;
      }
      if (msg.type === "binary") {
        if (this.readyState !== 1) return;
        const bytes = msg.data instanceof Uint8Array ? msg.data : new Uint8Array(msg.data);
        const payload =
          this.binaryType === "arraybuffer"
            ? bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength)
            : new Blob([bytes]);
        this.#emitEvent("message", new MessageEvent("message", { data: payload }));
        return;
      }
      if (msg.type === "error") {
        this.#emitEvent("error", new Event("error"));
        return;
      }
      if (msg.type === "close") {
        this.#finishClose(msg.code ?? 1000, msg.reason ?? "");
      }
    }

    #finishClose(code, reason) {
      if (this.readyState === 3) return;
      this.readyState = 3;
      this.#queue.length = 0;
      const port = this.#port;
      this.#port = null;
      if (port) {
        void this.#sendChain.finally(() => {
          try {
            port.close();
          } catch {
            /* ignore */
          }
        });
      }
      this.#emitEvent(
        "close",
        new CloseEvent("close", {
          code,
          reason,
          wasClean: code === 1000,
        }),
      );
    }

    #enqueueSend(data) {
      const port = this.#port;
      if (!port) return;
      this.#sendChain = this.#sendChain.then(async () => {
        if (typeof data === "string") {
          port.postMessage({ type: "text", data });
          return;
        }
        if (data instanceof Blob) {
          const buf = await data.arrayBuffer();
          port.postMessage({ type: "binary", data: new Uint8Array(buf) });
          return;
        }
        if (data instanceof ArrayBuffer) {
          port.postMessage({ type: "binary", data: new Uint8Array(data) });
          return;
        }
        if (ArrayBuffer.isView(data)) {
          port.postMessage({
            type: "binary",
            data: new Uint8Array(data.buffer, data.byteOffset, data.byteLength),
          });
          return;
        }
        port.postMessage({ type: "text", data: String(data) });
      });
    }

    send(data) {
      if (this.readyState === 0) {
        this.#queue.push(data);
        return;
      }
      if (this.readyState !== 1) {
        throw new DOMException("WebSocket is not open", "InvalidStateError");
      }
      this.#enqueueSend(data);
    }

    close(code = 1000, reason = "") {
      if (this.readyState >= 2) return;
      this.readyState = 2;
      const port = this.#port;
      if (port) {
        this.#sendChain = this.#sendChain.then(() => {
          try {
            port.postMessage({ type: "close", code, reason });
          } catch {
            /* ignore */
          }
        });
      }
      this.#finishClose(code, reason);
    }
  }

  function WrappedWebSocket(url, protocols) {
    const proxyUrl = resolveProxyUrl(url);
    if (proxyUrl !== null) {
      return new AkbuzatProxiedWebSocket(proxyUrl, protocols);
    }
    return protocols !== undefined ? new NativeWebSocket(url, protocols) : new NativeWebSocket(url);
  }
  WrappedWebSocket.CONNECTING = 0;
  WrappedWebSocket.OPEN = 1;
  WrappedWebSocket.CLOSING = 2;
  WrappedWebSocket.CLOSED = 3;
  WrappedWebSocket.prototype = NativeWebSocket.prototype;
  Object.defineProperty(WrappedWebSocket, Symbol.hasInstance, {
    value(instance) {
      return instance instanceof AkbuzatProxiedWebSocket || instance instanceof NativeWebSocket;
    },
  });

  Object.defineProperty(window, "WebSocket", {
    value: WrappedWebSocket,
    configurable: true,
    writable: true,
  });
})();
