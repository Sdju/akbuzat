import { NoiseWebSocketChannel, type SocketFactory } from "@akbuzat/core/modules/noise/index.ts";
import {
  AkbuzatRpcError,
  hubSocketUrl,
  type AkbuzatEvent,
  type JsonRpcResponse,
  type PeerInvitation,
} from "@akbuzat/core/modules/protocol/index.ts";

export interface RemoteRpcOptions {
  timeoutMs?: number;
  retries?: number;
  retryDelayMs?: number;
  createSocket?: SocketFactory;
}

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

async function openChannelWithRetry(
  peer: PeerInvitation,
  localPrivateKey: Uint8Array,
  options: RemoteRpcOptions = {},
): Promise<NoiseWebSocketChannel> {
  const url = hubSocketUrl(peer, "join");
  const remotePublicKey = new Uint8Array(peer.public);
  const retries = options.retries ?? 15;
  const retryDelayMs = options.retryDelayMs ?? 120;

  let lastError: unknown;
  for (let attempt = 0; attempt <= retries; attempt++) {
    try {
      return await NoiseWebSocketChannel.connect({
        url,
        localPrivateKey,
        remotePublicKey,
        initiator: true,
        timeoutMs: options.timeoutMs ?? 10_000,
        createSocket: options.createSocket,
      });
    } catch (error) {
      lastError = error;
      if (attempt < retries) {
        await sleep(retryDelayMs);
      }
    }
  }
  throw lastError instanceof Error ? lastError : new Error(String(lastError));
}

/**
 * Executes a single E2EE JSON-RPC call over Akbuzat Hub (Noise KK over WebSocket).
 * Retries happen strictly before the command is sent (rendezvous miss), never after.
 */
export async function callRemoteRpc<T = unknown>(
  peer: PeerInvitation,
  localPrivateKey: Uint8Array,
  method: string,
  params: Record<string, unknown> = {},
  options: RemoteRpcOptions = {},
): Promise<T> {
  const channel = await openChannelWithRetry(peer, localPrivateKey, options);
  try {
    channel.sendJson({
      jsonrpc: "2.0",
      id: 1,
      method,
      params,
    });
    const reply = await channel.recvJson<JsonRpcResponse<T>>(options.timeoutMs ?? 60_000);
    if (reply.error) {
      throw new AkbuzatRpcError(reply.error.code, reply.error.message);
    }
    return reply.result as T;
  } finally {
    channel.close();
  }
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
  const channel = await openChannelWithRetry(peer, localPrivateKey, options);
  let closed = false;

  try {
    channel.sendJson({
      jsonrpc: "2.0",
      id: 1,
      method: "events.subscribe",
      params: {
        topic: params.topic,
        ...(params.source ? { source: params.source } : {}),
      },
    });
    const ack = await channel.recvJson<JsonRpcResponse<boolean>>(15_000);
    if (ack.error) {
      throw new AkbuzatRpcError(ack.error.code, ack.error.message);
    }
  } catch (error) {
    channel.close();
    throw error;
  }

  void (async () => {
    try {
      while (!closed) {
        const frame = await channel.recvJson<{
          method?: string;
          params?: AkbuzatEvent;
        }>(24 * 60 * 60 * 1000);
        if (frame.method === "events.message" && frame.params) {
          handlers.onEvent(frame.params);
        }
      }
    } catch (error) {
      if (!closed) {
        closed = true;
        handlers.onClose?.(error instanceof Error ? error.message : String(error));
      }
    }
  })();

  return {
    close() {
      if (closed) return;
      closed = true;
      channel.close();
    },
  };
}
