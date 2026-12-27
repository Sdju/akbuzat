import { describe, expect, it } from "vite-plus/test";
import {
  FLAG_FIN,
  FrameKind,
  MAX_MUX_PAYLOAD,
  MUX_VERSION,
  decodeMuxFrame,
  encodeMuxFrame,
} from "../modules/noise/index.ts";
import {
  PROXY_BOOT_PATH,
  buildAppSubdomainOrigin,
  decodeProxyBootstrapHash,
  deriveHubOriginFromSubdomain,
  encodeProxyBootstrapHash,
  injectWsShimHtml,
  isSubdomainInternalPath,
} from "../modules/protocol/index.ts";

describe("Noise Mux v2 framing", () => {
  it("encodes and decodes binary mux frames losslessly", () => {
    const payload = new TextEncoder().encode("hello e2e proxy");
    const encoded = encodeMuxFrame({
      kind: FrameKind.HttpResBody,
      streamId: 0x01020304,
      flags: FLAG_FIN,
      payload,
    });
    expect(encoded[0]).toBe(MUX_VERSION);
    expect(encoded[1]).toBe(FrameKind.HttpResBody);
    const decoded = decodeMuxFrame(encoded);
    expect(decoded.kind).toBe(FrameKind.HttpResBody);
    expect(decoded.streamId).toBe(0x01020304);
    expect(decoded.flags).toBe(FLAG_FIN);
    expect(new TextDecoder().decode(decoded.payload)).toBe("hello e2e proxy");
  });

  it("rejects payloads exceeding Noise frame limit", () => {
    expect(() =>
      encodeMuxFrame({
        kind: FrameKind.HttpResBody,
        streamId: 1,
        flags: FLAG_FIN,
        payload: new Uint8Array(MAX_MUX_PAYLOAD + 1),
      }),
    ).toThrow();
  });
});

describe("Subdomain E2E proxy routing, bootstrap hash & HTML WS shim", () => {
  it("builds single-level subdomain origins matching *.hub-domain and derives parent origin", () => {
    const origin = buildAppSubdomainOrigin("https://hub.example.com", "myide", "pc-home-1");
    expect(origin).toMatch(/^https:\/\/myide--pc-home-1-[a-f0-9]{32}\.hub\.example\.com$/);
    expect(deriveHubOriginFromSubdomain(origin)).toBe("https://hub.example.com");

    const local = buildAppSubdomainOrigin("http://localhost:4181", "myide", "pc1");
    expect(local).toMatch(/^http:\/\/myide--pc1-[a-f0-9]{32}\.localhost:4181$/);
    expect(deriveHubOriginFromSubdomain(local)).toBe("http://localhost:4181");

    expect(() => buildAppSubdomainOrigin("http://127.0.0.1:4181", "myide", "pc1")).toThrow();
  });

  it("isolates IDs even when their readable slugs collide", () => {
    const origin = (app: string, profile: string) =>
      buildAppSubdomainOrigin("https://hub.example.com", app, profile);
    expect(origin("a-b", "pc")).not.toBe(origin("a--b", "pc"));
    const prefix = "x".repeat(62);
    const a = prefix + "a";
    const b = prefix + "b";
    expect(origin(a, a)).not.toBe(origin(b, a));
    expect(origin(a, a)).not.toBe(origin(a, b));
    expect(origin(a, a)).toBe(origin(a, a));
    expect(new URL(origin(a, a)).hostname.split(".")[0]!.length).toBeLessThanOrEqual(63);
  });

  it("only reserves /sw.js and /_akbuzat/* on isolated app subdomains", () => {
    expect(isSubdomainInternalPath(PROXY_BOOT_PATH)).toBe(true);
    expect(isSubdomainInternalPath("/sw.js")).toBe(true);
    expect(isSubdomainInternalPath("/_akbuzat/ws-shim.js")).toBe(true);
    expect(isSubdomainInternalPath("/_akbuzat/assets/app.js")).toBe(true);

    expect(isSubdomainInternalPath("/")).toBe(false);
    expect(isSubdomainInternalPath("/healthz")).toBe(false);
    expect(isSubdomainInternalPath("/index.html")).toBe(false);
    expect(isSubdomainInternalPath("/sw.js.map")).toBe(false);
    expect(isSubdomainInternalPath("/api/items")).toBe(false);
  });

  it("encodes and decodes ephemeral proxy bootstrap hashes safely", () => {
    const payload = {
      v: 1 as const,
      app: "myide",
      hub: "wss://hub.example.com",
      route: "a".repeat(64),
      publicHex: "b".repeat(64),
      privateKeyHex: "c".repeat(64),
      hubOrigin: "https://hub.example.com",
      expiresAtMs: Date.now() + 60_000,
    };
    const hash = encodeProxyBootstrapHash(payload);
    expect(hash.startsWith("#ak_boot=")).toBe(true);
    expect(decodeProxyBootstrapHash(hash)).toEqual(payload);
    expect(decodeProxyBootstrapHash("#other=123")).toBeNull();
    expect(decodeProxyBootstrapHash("#ak_boot=not-valid-base64!!!")).toBeNull();
  });

  it("injects ws-shim script tag right after <head> once", () => {
    const html = "<!doctype html><html><head><title>App</title></head><body>Hi</body></html>";
    const injected = injectWsShimHtml(html);
    expect(injected).toContain(
      '<head><script src="/_akbuzat/ws-shim.js"></script><title>App</title>',
    );
    expect(injectWsShimHtml(injected)).toBe(injected);
  });
});
