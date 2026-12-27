import {
  ReconnectingMuxClient,
  bytesToHex,
  generateKeypair,
  type SocketFactory,
  type TunnelStatusSnapshot,
} from "@akbuzat/core/modules/noise/index.ts";
import {
  AkbuzatRpcError,
  hubSocketUrl,
  keyArrayToHex,
  parsePeerInvitation,
  type AkbuzatEvent,
  type JsonRpcResponse,
  type PeerInvitation,
  type ProxySessionResponse,
} from "@akbuzat/core/modules/protocol/index.ts";

export interface RemoteRpcOptions {
  timeoutMs?: number;
  retries?: number;
  retryDelayMs?: number;
  createSocket?: SocketFactory;
}

interface PooledEntry {
  client: ReconnectingMuxClient;
  listeners: Set<(status: TunnelStatusSnapshot) => void>;
}

const pool = new Map<string, PooledEntry>();

function poolKey(peer: PeerInvitation, localPrivateKey: Uint8Array): string {
  const privPrefix = bytesToHex(localPrivateKey.subarray(0, 8));
  return `${peer.hub}|${peer.route}|${privPrefix}`;
}

function getOrCreateMux(
  peer: PeerInvitation,
  localPrivateKey: Uint8Array,
  options: RemoteRpcOptions = {},
): PooledEntry {
  const key = poolKey(peer, localPrivateKey);
  const existing = pool.get(key);
  if (existing) return existing;

  const listeners = new Set<(status: TunnelStatusSnapshot) => void>();
  const client = new ReconnectingMuxClient({
    url: hubSocketUrl(peer, "join"),
    localPrivateKey,
    remotePublicKey: new Uint8Array(peer.public),
    timeoutMs: options.timeoutMs ?? 10_000,
    retries: options.retries ?? 15,
    retryDelayMs: options.retryDelayMs ?? 120,
    keepaliveMs: options.createSocket ? 0 : 20_000,
    autoReconnect: !options.createSocket,
    createSocket: options.createSocket,
    onStatus(status) {
      for (const fn of listeners) fn(status);
    },
  });
  const entry: PooledEntry = { client, listeners };
  pool.set(key, entry);
  return entry;
}

export function subscribeTunnelStatus(
  peer: PeerInvitation,
  localPrivateKey: Uint8Array,
  listener: (status: TunnelStatusSnapshot) => void,
): () => void {
  const entry = getOrCreateMux(peer, localPrivateKey);
  entry.listeners.add(listener);
  listener(entry.client.getStatus());
  return () => {
    entry.listeners.delete(listener);
  };
}

export function reconnectTunnel(peer: PeerInvitation, localPrivateKey: Uint8Array): void {
  const key = poolKey(peer, localPrivateKey);
  const entry = pool.get(key);
  entry?.client.reconnect();
}

export function closeTunnel(peer: PeerInvitation, localPrivateKey: Uint8Array): void {
  const key = poolKey(peer, localPrivateKey);
  const entry = pool.get(key);
  if (!entry) return;
  entry.client.close();
  pool.delete(key);
}

export function closeAllTunnels(): void {
  for (const entry of pool.values()) {
    entry.client.close();
  }
  pool.clear();
}

/**
 * Executes an E2EE JSON-RPC call over a persistent multiplexed Noise KK v2 tunnel.
 */
export async function callRemoteRpc<T = unknown>(
  peer: PeerInvitation,
  localPrivateKey: Uint8Array,
  method: string,
  params: Record<string, unknown> = {},
  options: RemoteRpcOptions = {},
): Promise<T> {
  // When a custom SocketFactory is supplied (e.g. unit/interop tests), use a dedicated
  // one-shot multiplexed client so test teardown leaves no open sockets.
  if (options.createSocket) {
    const temp = new ReconnectingMuxClient({
      url: hubSocketUrl(peer, "join"),
      localPrivateKey,
      remotePublicKey: new Uint8Array(peer.public),
      timeoutMs: options.timeoutMs ?? 10_000,
      retries: options.retries ?? 15,
      retryDelayMs: options.retryDelayMs ?? 120,
      keepaliveMs: 0,
      autoReconnect: false,
      createSocket: options.createSocket,
    });
    try {
      const reply = await temp.callRpc<JsonRpcResponse<T>>(
        method,
        params,
        options.timeoutMs ?? 60_000,
      );
      if (reply.error) {
        throw new AkbuzatRpcError(reply.error.code, reply.error.message);
      }
      return reply.result as T;
    } finally {
      temp.close();
    }
  }

  const entry = getOrCreateMux(peer, localPrivateKey, options);
  const reply = await entry.client.callRpc<JsonRpcResponse<T>>(
    method,
    params,
    options.timeoutMs ?? 60_000,
  );
  if (reply.error) {
    throw new AkbuzatRpcError(reply.error.code, reply.error.message);
  }
  return reply.result as T;
}

export interface EphemeralProxyCredentials {
  app: string;
  hub: string;
  route: string;
  publicHex: string;
  privateKeyHex: string;
  expiresAtMs: number;
}

/**
 * Requests a short-lived, single-app Noise KK proxy grant scoped exclusively to `apps.proxy.<appId>`.
 * The device's master private key never leaves the main Hub origin.
 */
export async function createEphemeralProxySession(
  peer: PeerInvitation,
  localPrivateKey: Uint8Array,
  appId: string,
  options: RemoteRpcOptions = {},
): Promise<EphemeralProxyCredentials> {
  const ephemeral = generateKeypair();
  const raw = await callRemoteRpc<ProxySessionResponse>(
    peer,
    localPrivateKey,
    "proxy.session.create",
    {
      app: appId,
      publicKey: bytesToHex(ephemeral.publicKey),
    },
    options,
  );
  const invitation = parsePeerInvitation(raw.invitation);
  return {
    app: raw.app,
    hub: invitation.hub,
    route: invitation.route,
    publicHex: keyArrayToHex(invitation.public),
    privateKeyHex: bytesToHex(ephemeral.privateKey),
    expiresAtMs: raw.expiresAtMs,
  };
}

export interface RemoteSubscriptionHandle {
  close(): void;
}

export async function subscribeRemoteEvents(
  peer: PeerInvitation,
  localPrivateKey: Uint8Array,
  params: { topic: string; source?: string },
  handlers: {
    onEvent: (event: AkbuzatEvent) => void;
    onClose?: (reason?: string) => void;
  },
  options: RemoteRpcOptions = {},
): Promise<RemoteSubscriptionHandle> {
  const dedicated = Boolean(options.createSocket);
  const client = dedicated
    ? new ReconnectingMuxClient({
        url: hubSocketUrl(peer, "join"),
        localPrivateKey,
        remotePublicKey: new Uint8Array(peer.public),
        timeoutMs: options.timeoutMs ?? 10_000,
        retries: options.retries ?? 15,
        retryDelayMs: options.retryDelayMs ?? 120,
        keepaliveMs: 0,
        autoReconnect: false,
        createSocket: options.createSocket,
      })
    : getOrCreateMux(peer, localPrivateKey, options).client;

  let closed = false;
  try {
    const sub = await client.subscribeRpc(
      {
        topic: params.topic,
        ...(params.source ? { source: params.source } : {}),
      },
      {
        onEvent(raw) {
          const frame = raw as { method?: string; params?: AkbuzatEvent };
          if (frame.method === "events.message" && frame.params) {
            handlers.onEvent(frame.params);
          }
        },
        onClose(reason) {
          if (!closed) {
            closed = true;
            handlers.onClose?.(reason);
          }
        },
      },
    );
    const ack = sub.reply as JsonRpcResponse<boolean>;
    if (ack.error) {
      sub.close();
      if (dedicated) client.close();
      throw new AkbuzatRpcError(ack.error.code, ack.error.message);
    }
    return {
      close() {
        if (closed) return;
        closed = true;
        sub.close();
        if (dedicated) client.close();
      },
    };
  } catch (err) {
    if (dedicated) client.close();
    throw err;
  }
}
