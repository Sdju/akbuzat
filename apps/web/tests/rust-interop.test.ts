import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vite-plus/test";
import WebSocket from "ws";
import {
  ReconnectingMuxClient,
  bytesToHex,
  generateKeypair,
  type BinarySocketLike,
} from "@akbuzat/core/modules/noise/index.ts";
import { hubSocketUrl, parsePeerInvitation } from "@akbuzat/core/modules/protocol/index.ts";
import {
  callRemoteRpc,
  createEphemeralProxySession,
  subscribeRemoteEvents,
} from "../packages/client/modules/remote-transport/index.ts";
import { hexToBytes } from "@akbuzat/core/modules/noise/index.ts";

const repoRoot = fileURLToPath(new URL("../../..", import.meta.url));
const akbuzatBin = resolve(repoRoot, "target/debug/akbuzat");

function hasCaddy(): boolean {
  if (existsSync(resolve(repoRoot, "target/usr/bin/caddy"))) return true;
  try {
    execFileSync("which", ["caddy"], { stdio: "ignore" });
    return true;
  } catch {
    return false;
  }
}

function freePort(): Promise<number> {
  return new Promise((resolvePort, reject) => {
    const srv = createServer();
    srv.listen(0, "127.0.0.1", () => {
      const addr = srv.address();
      if (!addr || typeof addr === "string") {
        srv.close();
        reject(new Error("failed to allocate port"));
        return;
      }
      const { port } = addr;
      srv.close(() => resolvePort(port));
    });
    srv.on("error", reject);
  });
}

function createNodeSocket(url: string): BinarySocketLike {
  return new WebSocket(url) as unknown as BinarySocketLike;
}

function stopProcess(proc: ChildProcess | undefined): Promise<void> {
  if (!proc || proc.exitCode !== null) return Promise.resolve();
  return new Promise((done) => {
    proc.once("exit", () => done());
    proc.kill("SIGTERM");
    setTimeout(() => {
      if (proc.exitCode === null) proc.kill("SIGKILL");
      done();
    }, 3_000);
  });
}

const canRunLive = existsSync(akbuzatBin) && hasCaddy();

describe.skipIf(!canRunLive)("Rust Akbuzat UI module + Hub E2EE Noise KK interop", () => {
  it("authenticates operator cookie session, manages clients via RPC, serves UI and speaks Noise KK over Hub", async () => {
    const runtime = mkdtempSync(join(tmpdir(), "ak-client-e2e-"));
    const hubPort = await freePort();
    const hubAddr = `127.0.0.1:${hubPort}`;
    let hubProc: ChildProcess | undefined;
    let daemonProc: ChildProcess | undefined;

    try {
      hubProc = spawn(akbuzatBin, ["hub", "serve", hubAddr, "--token", "interop-hub-secret"], {
        cwd: repoRoot,
        stdio: "ignore",
      });
      daemonProc = spawn(resolve(repoRoot, "scripts/run"), [runtime], {
        cwd: repoRoot,
        env: { ...process.env, AKBUZAT_HUB_TOKEN: "interop-hub-secret" },
        stdio: "ignore",
      });

      const clientJson = join(runtime, "client.json");
      for (let i = 0; i < 100 && !existsSync(clientJson); i++) {
        await new Promise((r) => setTimeout(r, 50));
      }
      expect(existsSync(clientJson)).toBe(true);

      expect(JSON.parse(readFileSync(clientJson, "utf8")).token).toBeUndefined();
      const { url, token } = JSON.parse(
        execFileSync(akbuzatBin, ["--runtime", runtime, "operator-token", "--json"], {
          encoding: "utf8",
        }),
      ) as {
        url: string;
        token: string;
      };
      const base = new URL(url).origin;

      // 1. Unauthenticated session status & RPC rejection
      const preSession = (await (await fetch(`${base}/api/v1/session`)).json()) as {
        authenticated: boolean;
      };
      expect(preSession.authenticated).toBe(false);
      expect(
        (
          await fetch(`${base}/api/v1/rpc`, {
            method: "POST",
            headers: { "Content-Type": "application/json" },
            body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "apps.list" }),
          })
        ).status,
      ).toBe(401);

      // 2. Login via Rust /api/v1/session sets HttpOnly SameSite=Strict cookie
      const loginRes = await fetch(`${base}/api/v1/session`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Origin: base },
        body: JSON.stringify({ token }),
      });
      expect(loginRes.status).toBe(200);
      const setCookie = loginRes.headers.get("set-cookie") ?? "";
      expect(setCookie).toContain("akbuzat_session=");
      expect(setCookie).toContain("HttpOnly");
      expect(setCookie).toContain("SameSite=Strict");
      const cookieHeader = setCookie.split(";")[0]!;

      // Cross-origin cookie usage must be blocked
      const crossSiteRes = await fetch(`${base}/api/v1/rpc`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Cookie: cookieHeader,
          Origin: "https://myide.ak.localhost:8443",
        },
        body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "apps.list" }),
      });
      expect(crossSiteRes.status).toBe(401);

      // Same-origin cookie RPC works for clients.pair / clients.list / clients.qr
      const rpc = async <T>(method: string, params: Record<string, unknown> = {}) => {
        const res = await fetch(`${base}/api/v1/rpc`, {
          method: "POST",
          headers: {
            "Content-Type": "application/json",
            Cookie: cookieHeader,
            Origin: base,
          },
          body: JSON.stringify({ jsonrpc: "2.0", id: 1, method, params }),
        });
        expect(res.status).toBe(200);
        return (await res.json()) as { result: T };
      };

      const hubCfg = await rpc<{ url: string | null; hasToken: boolean }>("hub.config");
      expect(hubCfg.result.hasToken).toBe(true);

      const clientKeys = generateKeypair();
      const pubHex = bytesToHex(clientKeys.publicKey);
      const paired = await rpc<{ invitation: unknown; qrDataUrl: string }>("clients.pair", {
        id: "vue-web",
        hub: `ws://${hubAddr}`,
        publicKey: pubHex,
        permissions: [
          "apps.get.myide",
          "apps.proxy.myide",
          "services.echo.copy",
          "events.subscribe.@operator.demo.done",
        ],
      });
      expect(paired.result.qrDataUrl.startsWith("data:image/png;base64,")).toBe(true);
      const peer = parsePeerInvitation(paired.result.invitation);

      const listed = await rpc<Array<{ id: string; private?: unknown }>>("clients.list");
      expect(listed.result.map((c) => c.id)).toEqual(["vue-web"]);
      expect(listed.result[0]?.private).toBeUndefined();

      // 3. Verify built static UI served directly by Rust Akbuzat if dist exists
      if (existsSync(resolve(repoRoot, "apps/web/dist/index.html"))) {
        const html = await (await fetch(`${base}/`)).text();
        expect(html).toContain("Akbuzat");
        const remoteHtml = await (await fetch(`${base}/remote.html`)).text();
        expect(remoteHtml).toContain("Akbuzat");
      }

      // 4. Verify E2EE Noise KK v2 over Rust Hub directly from TS client
      const apps = await callRemoteRpc<string[]>(
        peer,
        clientKeys.privateKey,
        "apps.list",
        {},
        {
          createSocket: createNodeSocket,
        },
      );
      expect(apps).toEqual(["myide"]);

      const appStatus = await callRemoteRpc<{ id: string; running: boolean; proxyable?: boolean }>(
        peer,
        clientKeys.privateKey,
        "apps.get",
        { id: "myide" },
        { createSocket: createNodeSocket },
      );
      expect(appStatus).toEqual({ id: "myide", running: false, proxyable: true });

      // 4b. Verify isolated ephemeral proxy session + E2EE HTTP proxy over Noise KK v2!
      const eph = await createEphemeralProxySession(peer, clientKeys.privateKey, "myide", {
        createSocket: createNodeSocket,
      });
      const mux = new ReconnectingMuxClient({
        url: hubSocketUrl({ hub: eph.hub, route: eph.route }, "join"),
        localPrivateKey: hexToBytes(eph.privateKeyHex),
        remotePublicKey: hexToBytes(eph.publicHex),
        keepaliveMs: 0,
        autoReconnect: false,
        createSocket: createNodeSocket,
      });
      try {
        const proxied = await mux.proxyHttp({
          app: "myide",
          method: "GET",
          path: "/hello-e2e?from=phone",
          headers: [["accept", "text/plain"]],
        });
        expect(proxied.status).toBe(200);
        const text = await new Response(proxied.body).text();
        expect(text).toContain("Akbuzat demo");
        expect(text).toContain("path=/hello-e2e?from=phone");
      } finally {
        mux.close();
      }

      const echoed = await callRemoteRpc<{ value: string }>(
        peer,
        clientKeys.privateKey,
        "services.call",
        { method: "echo.copy", params: { value: "akbuzat-vue-e2ee" } },
        { createSocket: createNodeSocket },
      );
      expect(echoed).toEqual({ value: "akbuzat-vue-e2ee" });

      await expect(
        callRemoteRpc(
          peer,
          clientKeys.privateKey,
          "apps.stop",
          { id: "myide" },
          {
            createSocket: createNodeSocket,
          },
        ),
      ).rejects.toThrow("permission denied");

      const received: unknown[] = [];
      const sub = await subscribeRemoteEvents(
        peer,
        clientKeys.privateKey,
        { topic: "demo.done", source: "@operator" },
        {
          onEvent(ev) {
            received.push(ev);
          },
        },
        { createSocket: createNodeSocket },
      );

      await rpc("events.emit", { topic: "demo.done", data: { from: "direct-rust-ui" } });

      for (let i = 0; i < 40 && received.length === 0; i++) {
        await new Promise((r) => setTimeout(r, 50));
      }
      sub.close();
      expect(received).toHaveLength(1);
      expect(received[0]).toMatchObject({
        topic: "demo.done",
        data: { from: "direct-rust-ui" },
      });

      // 5. Revoke client through Rust RPC
      expect((await rpc<boolean>("clients.revoke", { id: "vue-web" })).result).toBe(true);
      expect((await rpc<unknown[]>("clients.list")).result).toEqual([]);
    } finally {
      await stopProcess(daemonProc);
      await stopProcess(hubProc);
      rmSync(runtime, { recursive: true, force: true });
    }
  });
});
