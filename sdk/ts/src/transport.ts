import { AkbuzatRpcError, AkbuzatTransportError } from './errors.ts'
import type { EventMessage, Params, SubscribeOptions, Subscription } from './types.ts'

export interface RpcCallOptions {
  timeoutMs?: number
  signal?: AbortSignal
}

interface JsonRpcReply {
  jsonrpc?: string
  id?: number | string | null
  result?: unknown
  error?: { code: number; message: string }
}

interface TopicListener {
  handler: (event: EventMessage<unknown>) => void
  onError?: (err: unknown) => void
}

interface PendingWsRequest {
  method: string
  resolve: (result: unknown) => void
  reject: (err: unknown) => void
}

type NodeWebSocketCtor = new (
  address: string,
  options?: { headers?: Record<string, string> }
) => WebSocket

export class RpcTransport {
  readonly apiUrl: string
  readonly token: string
  readonly defaultTimeoutMs: number
  private readonly dialogTimeoutMs: number
  readonly autoReconnect: boolean
  readonly reconnectDelayMs: number
  private readonly fetchImpl: typeof globalThis.fetch
  private nextId = 0

  // Multiplexed WebSocket event bus state
  private ws: WebSocket | null = null
  private wsConnecting: Promise<WebSocket> | null = null
  private readonly listeners = new Map<string, Set<TopicListener>>()
  private readonly pendingWs = new Map<number, PendingWsRequest>()
  private reconnectTimer: ReturnType<typeof setTimeout> | null = null
  private reconnectAttempt = 0
  private closed = false

  constructor(options: {
    apiUrl: string
    token: string
    timeoutMs?: number
    autoReconnect?: boolean
    reconnectDelayMs?: number
    fetch?: typeof globalThis.fetch
  }) {
    this.apiUrl = options.apiUrl
    this.token = options.token
    this.dialogTimeoutMs = options.timeoutMs ?? 330_000
    this.defaultTimeoutMs = options.timeoutMs ?? 60_000
    this.autoReconnect = options.autoReconnect ?? true
    this.reconnectDelayMs = options.reconnectDelayMs ?? 500
    this.fetchImpl = options.fetch ?? globalThis.fetch
  }

  async rpc<T = unknown>(
    method: string,
    params: Params = {},
    options: RpcCallOptions = {}
  ): Promise<T> {
    const id = ++this.nextId
    const timeoutMs = options.timeoutMs ??
      (method.startsWith('dialogs.') ? this.dialogTimeoutMs : this.defaultTimeoutMs)
    const timeoutSignal = AbortSignal.timeout(timeoutMs)
    const signal = options.signal
      ? AbortSignal.any([options.signal, timeoutSignal])
      : timeoutSignal

    let response: Response
    try {
      response = await this.fetchImpl(this.apiUrl, {
        method: 'POST',
        redirect: 'error',
        signal,
        headers: {
          'Content-Type': 'application/json',
          Authorization: `Bearer ${this.token}`,
        },
        body: JSON.stringify({ jsonrpc: '2.0', id, method, params }),
      })
    } catch (cause) {
      throw new AkbuzatTransportError(`RPC transport error calling ${method}`, {
        url: this.apiUrl,
        cause,
      })
    }

    if (!response.ok) {
      throw new AkbuzatTransportError(`HTTP ${response.status} calling ${method}`, {
        status: response.status,
        url: this.apiUrl,
      })
    }

    let reply: JsonRpcReply
    try {
      reply = (await response.json()) as JsonRpcReply
    } catch (cause) {
      throw new AkbuzatTransportError(`Invalid JSON response calling ${method}`, {
        status: response.status,
        url: this.apiUrl,
        cause,
      })
    }

    if (reply.error) {
      throw new AkbuzatRpcError(reply.error.code, reply.error.message, { method })
    }
    return reply.result as T
  }

  async subscribe<T = unknown>(
    topic: string,
    handler: (event: EventMessage<T>) => void,
    options: SubscribeOptions = {}
  ): Promise<Subscription> {
    if (this.closed) {
      throw new AkbuzatTransportError('Client has been closed')
    }
    if (options.signal?.aborted) {
      throw new AkbuzatTransportError('Subscription aborted before connecting', {
        cause: options.signal.reason,
      })
    }

    const listener: TopicListener = {
      handler: handler as (event: EventMessage<unknown>) => void,
      onError: options.onError,
    }

    let topicSet = this.listeners.get(topic)
    const isNewTopic = !topicSet || topicSet.size === 0
    if (!topicSet) {
      topicSet = new Set()
      this.listeners.set(topic, topicSet)
    }
    topicSet.add(listener)

    if (isNewTopic) {
      try {
        await this.sendWsRpc('events.subscribe', { topic })
      } catch (err) {
        topicSet.delete(listener)
        if (topicSet.size === 0) {
          this.listeners.delete(topic)
          this.maybeCloseIdleSocket()
        }
        throw err
      }
    }

    let isClosed = false
    const close = () => {
      if (isClosed) return
      isClosed = true
      options.signal?.removeEventListener('abort', close)
      const current = this.listeners.get(topic)
      if (!current) return
      current.delete(listener)
      if (current.size === 0) {
        this.listeners.delete(topic)
        if (this.ws && this.ws.readyState === WebSocket.OPEN) {
          void this.sendWsRpc('events.unsubscribe', { topic }).catch(() => {})
        }
        this.maybeCloseIdleSocket()
      }
    }

    options.signal?.addEventListener('abort', close, { once: true })

    return {
      topic,
      get closed() {
        return isClosed
      },
      close,
    }
  }

  /**
   * Returns an async iterable stream of events for `topic`.
   * Exits cleanly when the caller breaks out of `for await`, calls `return()`, or aborts `signal`.
   */
  async *stream<T = unknown>(
    topic: string,
    options: { signal?: AbortSignal } = {}
  ): AsyncGenerator<EventMessage<T>, void, void> {
    const queue: EventMessage<T>[] = []
    let wake: (() => void) | null = null
    let streamError: unknown = null
    let done = false

    const notify = () => {
      const fn = wake
      wake = null
      fn?.()
    }

    const sub = await this.subscribe<T>(
      topic,
      (event) => {
        queue.push(event)
        notify()
      },
      {
        signal: options.signal,
        onError: (err) => {
          streamError = err
          notify()
        },
      }
    )

    const onAbort = () => {
      done = true
      notify()
    }
    options.signal?.addEventListener('abort', onAbort, { once: true })

    try {
      while (!done && !sub.closed) {
        while (queue.length > 0) {
          yield queue.shift()!
        }
        if (streamError !== null) {
          const err = streamError
          streamError = null
          throw err
        }
        if (done || sub.closed) break
        await new Promise<void>((resolve) => {
          wake = resolve
        })
      }
    } finally {
      options.signal?.removeEventListener('abort', onAbort)
      sub.close()
    }
  }

  /**
   * Closes the active WebSocket connection and prevents future reconnections.
   */
  close(): void {
    this.closed = true
    if (this.reconnectTimer !== null) {
      clearTimeout(this.reconnectTimer)
      this.reconnectTimer = null
    }
    this.listeners.clear()
    this.rejectAllPending(new AkbuzatTransportError('Client closed'))
    if (this.ws) {
      try {
        this.ws.close()
      } catch {
        // Ignore close errors.
      }
      this.ws = null
    }
    this.wsConnecting = null
  }

  private async sendWsRpc(method: string, params: Params): Promise<unknown> {
    const ws = await this.ensureSocket()
    const id = ++this.nextId
    return new Promise((resolve, reject) => {
      this.pendingWs.set(id, { method, resolve, reject })
      try {
        ws.send(JSON.stringify({ jsonrpc: '2.0', id, method, params }))
      } catch (err) {
        this.pendingWs.delete(id)
        reject(new AkbuzatTransportError(`Failed to send WebSocket RPC ${method}`, { cause: err }))
      }
    })
  }

  private ensureSocket(): Promise<WebSocket> {
    if (this.ws && this.ws.readyState === WebSocket.OPEN) {
      return Promise.resolve(this.ws)
    }
    if (this.wsConnecting) {
      return this.wsConnecting
    }

    const wsUrl = this.apiUrl.replace(/^http:/, 'ws:').replace(/^https:/, 'wss:')
    const WsCtor = globalThis.WebSocket as unknown as NodeWebSocketCtor

    this.wsConnecting = new Promise<WebSocket>((resolve, reject) => {
      let opened = false
      let ws: WebSocket
      try {
        ws = new WsCtor(wsUrl, {
          headers: { Authorization: `Bearer ${this.token}` },
        })
      } catch (err) {
        this.wsConnecting = null
        reject(new AkbuzatTransportError('Failed to create WebSocket connection', { url: wsUrl, cause: err }))
        return
      }

      ws.addEventListener('open', () => {
        opened = true
        this.ws = ws
        this.wsConnecting = null
        this.reconnectAttempt = 0
        resolve(ws)
      })

      ws.addEventListener('message', (evt) => {
        this.handleWsMessage(String(evt.data))
      })

      ws.addEventListener('error', (evt) => {
        const err = new AkbuzatTransportError('WebSocket connection error', {
          url: wsUrl,
          cause: evt,
        })
        if (!opened) {
          this.wsConnecting = null
          reject(err)
        } else {
          this.notifyListenersError(err)
        }
      })

      ws.addEventListener('close', () => {
        const wasCurrent = this.ws === ws
        if (wasCurrent) {
          this.ws = null
        }
        if (!opened) {
          this.wsConnecting = null
          reject(new AkbuzatTransportError('WebSocket closed before opening', { url: wsUrl }))
          return
        }
        this.rejectAllPending(new AkbuzatTransportError('WebSocket connection closed', { url: wsUrl }))
        if (wasCurrent && !this.closed && this.autoReconnect && this.listeners.size > 0) {
          this.scheduleReconnect()
        }
      })
    })

    return this.wsConnecting
  }

  private handleWsMessage(raw: string): void {
    let msg: {
      id?: number
      result?: unknown
      error?: { code: number; message: string }
      method?: string
      params?: EventMessage<unknown>
    }
    try {
      msg = JSON.parse(raw)
    } catch (err) {
      this.notifyListenersError(err)
      return
    }

    if (typeof msg.id === 'number') {
      const pending = this.pendingWs.get(msg.id)
      if (pending) {
        this.pendingWs.delete(msg.id)
        if (msg.error) {
          pending.reject(
            new AkbuzatRpcError(msg.error.code, msg.error.message, { method: pending.method })
          )
        } else {
          pending.resolve(msg.result)
        }
      }
      return
    }

    if (msg.method === 'events.message' && msg.params && typeof msg.params.topic === 'string') {
      const topicListeners = this.listeners.get(msg.params.topic)
      if (!topicListeners) return
      for (const listener of [...topicListeners]) {
        try {
          listener.handler(msg.params)
        } catch (err) {
          listener.onError?.(err)
        }
      }
    }
  }

  private scheduleReconnect(): void {
    if (this.reconnectTimer !== null || this.closed || this.listeners.size === 0) return
    const delay = Math.min(this.reconnectDelayMs * 2 ** this.reconnectAttempt, 15_000)
    this.reconnectAttempt += 1
    this.reconnectTimer = setTimeout(async () => {
      this.reconnectTimer = null
      if (this.closed || this.listeners.size === 0) return
      try {
        await this.ensureSocket()
        for (const topic of this.listeners.keys()) {
          await this.sendWsRpc('events.subscribe', { topic })
        }
      } catch (err) {
        this.notifyListenersError(err)
        if (!this.closed && this.listeners.size > 0) {
          this.scheduleReconnect()
        }
      }
    }, delay)
    const maybeTimer = this.reconnectTimer as unknown as { unref?: () => void }
    maybeTimer.unref?.()
  }

  private maybeCloseIdleSocket(): void {
    if (this.listeners.size === 0 && this.pendingWs.size === 0) {
      if (this.reconnectTimer !== null) {
        clearTimeout(this.reconnectTimer)
        this.reconnectTimer = null
      }
      if (this.ws) {
        const ws = this.ws
        this.ws = null
        try {
          ws.close()
        } catch {
          // Ignore close errors.
        }
      }
    }
  }

  private notifyListenersError(err: unknown): void {
    for (const set of this.listeners.values()) {
      for (const listener of set) {
        listener.onError?.(err)
      }
    }
  }

  private rejectAllPending(err: unknown): void {
    for (const [id, pending] of this.pendingWs.entries()) {
      this.pendingWs.delete(id)
      pending.reject(err)
    }
  }
}
