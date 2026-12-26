// Backend only. Never bundle a process credential into browser code.
type Params = Record<string, unknown>
type Grant = { id: string, ttl: number }

export type TrayStatus = 'active' | 'passive' | 'attention'
export type TrayIcon =
  | string
  | { path: string }
  | { pngBase64: string }
  | { name: string }

export type TrayAction =
  | { type: 'open_url', path?: string }
  | { type: 'app_start' }
  | { type: 'app_stop' }
  | { type: 'app_restart' }
  | { type: 'event', id: string, data?: unknown }

export type TrayMenuItem =
  | { separator: true }
  | {
      id: string
      label: string
      enabled?: boolean
      checked?: boolean
      action?: TrayAction
      items?: TrayMenuItem[]
    }

export type TraySpec = {
  title?: string
  tooltip?: string
  icon?: TrayIcon
  status?: TrayStatus
  click?: TrayAction
  items?: TrayMenuItem[]
}

export type TrayState = {
  app: string
  active: boolean
  dynamic: boolean
  backend: string
  available: boolean
  tray: TraySpec | null
}

export type TrayActionEvent = {
  app: string
  kind: 'activate' | 'menu'
  id: string
  data?: unknown
}

export type EventMessage<T = unknown> = {
  topic: string
  source: string | null
  data: T
}

export type Subscription = {
  close(): void
}

export function akbuzat(env: Record<string, string | undefined>) {
  const url = env.AKBUZAT_API
  const token = env.AKBUZAT_TOKEN
  const appId = env.AKBUZAT_APP_ID
  if (!url || !token) throw new Error('Missing Akbuzat credentials')
  let id = 0
  async function rpc<T = unknown>(method: string, params: Params = {}): Promise<T> {
    const response = await fetch(url!, {
      method: 'POST', redirect: 'error', signal: AbortSignal.timeout(60000),
      headers: {'Content-Type': 'application/json', Authorization: 'Bearer ' + token},
      body: JSON.stringify({jsonrpc: '2.0', id: ++id, method, params})
    })
    if (!response.ok) throw new Error('HTTP ' + response.status)
    const reply = await response.json()
    if (reply.error) throw Object.assign(new Error(reply.error.message), {code: reply.error.code})
    return reply.result as T
  }

  function subscribe<T = unknown>(
    topic: string,
    handler: (event: EventMessage<T>) => void,
    onError?: (err: unknown) => void
  ): Promise<Subscription> {
    const wsUrl = url!.replace(/^http:/, 'ws:').replace(/^https:/, 'wss:')
    const WsCtor = globalThis.WebSocket as unknown as new (
      address: string,
      options?: { headers?: Record<string, string> }
    ) => WebSocket
    const ws = new WsCtor(wsUrl, {headers: {Authorization: 'Bearer ' + token}})
    const reqId = ++id
    return new Promise((resolve, reject) => {
      let settled = false
      ws.addEventListener('open', () => {
        ws.send(JSON.stringify({jsonrpc: '2.0', id: reqId, method: 'events.subscribe', params: {topic}}))
      })
      ws.addEventListener('message', (evt) => {
        try {
          const msg = JSON.parse(String(evt.data))
          if (!settled && msg.id === reqId) {
            settled = true
            if (msg.error) {
              ws.close()
              reject(Object.assign(new Error(msg.error.message), {code: msg.error.code}))
            } else {
              resolve({close: () => ws.close()})
            }
            return
          }
          if (msg.method === 'events.message' && msg.params?.topic === topic) {
            handler(msg.params as EventMessage<T>)
          }
        } catch (err) {
          onError?.(err)
        }
      })
      ws.addEventListener('error', (err) => {
        if (!settled) {
          settled = true
          reject(err)
        } else {
          onError?.(err)
        }
      })
    })
  }

  async function hold(reason: string, ttl = 60) {
    const grant = await rpc<Grant>('lifecycle.hold', {reason, ttl})
    const params = {id: grant.id}
    let timer: ReturnType<typeof setTimeout>
    let released = false
    const controller = new AbortController()
    function schedule() {
      timer = setTimeout(async () => {
        try {
          await rpc('lifecycle.renew', params)
          if (!released) schedule()
        } catch (err) {
          if (!released) controller.abort(err)
        }
      }, grant.ttl * 333)
    }
    schedule()
    return {
      id: grant.id,
      signal: controller.signal,
      async release() {
        if (released) return
        released = true
        clearTimeout(timer)
        await rpc('lifecycle.release', params)
      }
    }
  }

  return {
    rpc,
    clients: {qr: (id: string) => rpc<{dataUrl: string}>('clients.qr', {id})},
    lifecycle: {hold},
    services: {
      call: <T = unknown>(method: string, params: Params, operation?: string) =>
        rpc<T>('services.call', {method, params, operation}),
      cancel: (id: string) => rpc<boolean>('services.cancel', {id})
    },
    events: {
      emit: (topic: string, data: unknown) => rpc('events.emit', {topic, data}),
      subscribe
    },
    tray: {
      list: () => rpc<{backend: string, available: boolean, apps: TrayState[]}>('tray.list'),
      get: (app?: string) => rpc<TrayState>('tray.get', app ? {app} : {}),
      set: (spec: TraySpec & {app?: string}) => rpc<TrayState>('tray.set', spec),
      clear: (app?: string) => rpc<boolean>('tray.clear', app ? {app} : {}),
      onAction: (handler: (event: TrayActionEvent) => void, onError?: (err: unknown) => void) => {
        if (!appId) throw new Error('Missing AKBUZAT_APP_ID')
        return subscribe<TrayActionEvent>(`tray.action.${appId}`, (msg) => handler(msg.data), onError)
      }
    }
  }
}
