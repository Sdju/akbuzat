// Backend only. Never bundle a process credential into browser code.
type Params = Record<string, unknown>
type Grant = { id: string, ttl: number }

export function akbuzat(env: Record<string, string | undefined>) {
  const url = env.AKBUZAT_API
  const token = env.AKBUZAT_TOKEN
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
    events: {emit: (topic: string, data: unknown) => rpc('events.emit', {topic, data})}
  }
}
