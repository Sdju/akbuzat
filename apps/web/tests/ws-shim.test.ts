import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";
import { expect, it, vi } from "vite-plus/test";

const shim = readFileSync(new URL("../public/_akbuzat/ws-shim.js", import.meta.url), "utf8");

it.each(["http", "https"])(
  "routes relative WebSockets on %s through the worker",
  async (scheme) => {
    const postMessage = vi.fn();
    class NativeSocket {}
    const window = {
      location: new URL(`${scheme}://app.example.com/page/`),
      WebSocket: NativeSocket as typeof WebSocket,
    };
    runInNewContext(shim, {
      window,
      navigator: { serviceWorker: { ready: Promise.resolve({ active: { postMessage } }) } },
      URL,
      EventTarget,
      MessageChannel,
    });

    const socket = new window.WebSocket("../socket?room=1", "chat");
    expect(socket.url).toBe(`${scheme === "https" ? "wss" : "ws"}://app.example.com/socket?room=1`);
    await vi.waitFor(() => expect(postMessage).toHaveBeenCalledOnce());
    expect(postMessage.mock.calls[0][0]).toEqual({
      type: "akbuzat:ws-open",
      path: "/socket?room=1",
      protocols: ["chat"],
    });
    postMessage.mock.calls[0][1][0].close();
    expect(new window.WebSocket("wss://other.example.com/socket")).toBeInstanceOf(NativeSocket);
  },
);
