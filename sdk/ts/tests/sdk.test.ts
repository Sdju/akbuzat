import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { createServer, type IncomingMessage } from 'node:http'
import type { Duplex } from 'node:stream'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { describe, it } from 'node:test'

import {
  AkbuzatClient,
  AkbuzatConfigError,
  AkbuzatRpcError,
  AkbuzatTransportError,
  RpcErrorCode,
  akbuzat,
  connectOptional,
  createClient,
  createServiceHandler,
  isAkbuzatRpcError,
  isHealthCheckPath,
  isRunningInAkbuzat,
  parseAppEndpoint,
  readAkbuzatEnv,
  runStdioService,
  trayActions,
  trayIconFromPngBuffer,
  trayItem,
  traySeparator,
  verifyServiceToken,
} from '../src/index.ts'
import { akbuzat as legacyAkbuzat } from '../akbuzat.ts'

// ---------------------------------------------------------------------------
// Minimal zero-dependency RFC 6455 WebSocket + HTTP JSON-RPC mock daemon
// ---------------------------------------------------------------------------

interface WsClient {
  socket: Duplex
  topics: Set<string>
  sendText(payload: string): void
}

function encodeWsTextFrame(text: string): Buffer {
  const payload = Buffer.from(text, 'utf8')
  const len = payload.length
  let header: Buffer
  if (len < 126) {
    header = Buffer.from([0x81, len])
  } else if (len < 65536) {
    header = Buffer.alloc(4)
    header[0] = 0x81
    header[1] = 126
    header.writeUInt16BE(len, 2)
  } else {
    header = Buffer.alloc(10)
    header[0] = 0x81
    header[1] = 127
    header.writeBigUInt64BE(BigInt(len), 2)
  }
  return Buffer.concat([header, payload])
}

function attachWsDecoder(socket: Duplex, onText: (text: string) => void) {
  let buf = Buffer.alloc(0)
  socket.on('data', (chunk: Buffer) => {
    buf = Buffer.concat([buf, chunk])
    while (buf.length >= 2) {
      const opcode = buf[0]! & 0x0f
      const masked = (buf[1]! & 0x80) !== 0
      let payloadLen = buf[1]! & 0x7f
      let offset = 2
      if (payloadLen === 126) {
        if (buf.length < 4) return
        payloadLen = buf.readUInt16BE(2)
        offset = 4
      } else if (payloadLen === 127) {
        if (buf.length < 10) return
        payloadLen = Number(buf.readBigUInt64BE(2))
        offset = 10
      }
      const maskLen = masked ? 4 : 0
      if (buf.length < offset + maskLen + payloadLen) return
      const mask = masked ? buf.subarray(offset, offset + 4) : null
      const payload = Buffer.from(buf.subarray(offset + maskLen, offset + maskLen + payloadLen))
      buf = buf.subarray(offset + maskLen + payloadLen)
      if (mask) {
        for (let i = 0; i < payload.length; i++) {
          payload[i] = payload[i]! ^ mask[i % 4]!
        }
      }
      if (opcode === 0x8) {
        socket.end()
        return
      }
      if (opcode === 0x9) {
        // Pong
        socket.write(Buffer.concat([Buffer.from([0x8a, payload.length]), payload]))
        continue
      }
      if (opcode === 0x1) {
        onText(payload.toString('utf8'))
      }
    }
  })
}

async function startMockDaemon(expectedToken = 'test-token') {
  const calls: Array<{ method: string; params: Record<string, unknown> }> = []
  const leases = new Map<string, { reason: string; ttl: number; renewals: number }>()
  const wsClients = new Set<WsClient>()
  let leaseSeq = 0
  let autostartPolls = 0

  function broadcastEvent(topic: string, source: string | null, data: unknown) {
    const frame = JSON.stringify({
      jsonrpc: '2.0',
      method: 'events.message',
      params: { topic, source, data },
    })
    for (const client of wsClients) {
      if (client.topics.has(topic)) {
        client.sendText(frame)
      }
    }
  }

  async function dispatch(method: string, params: Record<string, unknown>): Promise<unknown> {
    calls.push({ method, params })
    switch (method) {
      case 'api.methods':
        return ['api.methods', 'self.get', 'apps.list']
      case 'api.describe':
        return { method: params.method, params: 'id' }
      case 'api.schema':
        return { version: 1, methods: [{ method: 'apps.list', params: '' }] }
      case 'self.get':
        return { app: 'myide', admin: false, permissions: ['lifecycle.hold', 'tray.manage'] }
      case 'apps.list':
        return ['myide', 'postgres']
      case 'desktop.install':
      case 'desktop.uninstall':
        return { id: params.id, installed: method === 'desktop.install', changed: true }
      case 'apps.open':
        return {
          id: params.id,
          url: `https://myide.ak.localhost${typeof params.path === 'string' ? params.path : '/'}`,
          mode: params.mode ?? 'tab',
          requestedMode: params.mode ?? 'tab',
          browser: 'xdg-open',
          fallback: false,
        }
      case 'windows.open':
        return {
          id: params.app ?? 'myide',
          url: `https://myide.ak.localhost${typeof params.path === 'string' ? params.path : '/'}`,
          mode: params.mode ?? 'app',
          requestedMode: params.mode ?? 'app',
          browser: 'chromium',
          fallback: false,
        }
      case 'apps.get':
      case 'apps.start':
      case 'apps.stop':
        if (params.id === 'missing') {
          throw { code: RpcErrorCode.NOT_FOUND, message: 'unknown application' }
        }
        return { id: params.id, running: method !== 'apps.stop', domains: [`${params.id}.ak.localhost`] }
      case 'apps.logs':
        return { id: params.id, lines: [{ seq: 1, tsMs: 1000, stream: 'stdout', line: 'ready' }] }
      case 'apps.metrics':
        return {
          id: params.id,
          running: true,
          runtime: 'process',
          available: true,
          source: 'procfs',
          sampledAtMs: 1000,
          intervalMs: 2000,
          cpuPercent: 12.5,
          memoryBytes: 16_777_216,
          processCount: 2,
          reason: null,
        }
      case 'apps.add':
        return { id: (params.config as { id: string }).id, added: true, persisted: params.persist ?? true }
      case 'apps.remove':
        return { id: params.id, removed: true, persisted: params.persist ?? true }
      case 'config.reload':
        return { reloaded: true, added: [], updated: ['myide'], removed: [] }
      case 'autostart.status': {
        autostartPolls += 1
        return {
          enabled: true,
          configEnabled: true,
          disabledByEnv: false,
          maxConcurrency: 4,
          retries: 2,
          retryDelaySeconds: 2,
          running: autostartPolls < 2,
          runId: 1,
          startedAtMs: 1000,
          finishedAtMs: autostartPolls < 2 ? null : 1100,
          apps: [],
        }
      }
      case 'autostart.run':
        return { started: true, runId: 2, queued: ['postgres'] }
      case 'autostart.set':
        return {
          id: params.id,
          autostart: params.enabled ?? true,
          autostartOrder: params.order ?? 0,
          autostartDelaySeconds: params.delaySeconds ?? 0,
          restart: params.restart ?? 'no',
          restartDelaySeconds: params.restartDelaySeconds ?? 2,
          maxRestarts: params.maxRestarts ?? null,
          persisted: params.persist ?? true,
        }
      case 'lifecycle.hold': {
        const id = `lease-${++leaseSeq}`
        const ttl = Number(params.ttl ?? 60)
        leases.set(id, { reason: String(params.reason), ttl, renewals: 0 })
        return { id, ttl }
      }
      case 'lifecycle.renew': {
        const lease = leases.get(String(params.id))
        if (!lease) throw { code: RpcErrorCode.NOT_FOUND, message: 'unknown or expired lease' }
        lease.renewals += 1
        return { id: params.id, ttl: lease.ttl }
      }
      case 'lifecycle.release': {
        const deleted = leases.delete(String(params.id))
        if (!deleted) throw { code: RpcErrorCode.NOT_FOUND, message: 'unknown or expired lease' }
        return true
      }
      case 'lifecycle.list':
        return [...leases.entries()].map(([id, l]) => ({
          id,
          reason: l.reason,
          ttl: l.ttl,
          remainingMs: l.ttl * 1000,
        }))
      case 'power.inhibit':
        return { id: 'pwr-1', ttl: Number(params.ttl ?? 300), backend: 'systemd-logind' }
      case 'power.renew':
        return { id: String(params.id), ttl: 300, backend: 'systemd-logind' }
      case 'power.release':
        return true
      case 'power.list':
        return [
          {
            id: 'pwr-1',
            reason: 'Training',
            ttl: 300,
            remainingMs: 299000,
            backend: 'systemd-logind',
          },
        ]
      case 'services.list':
        return ['echo.copy', 'demo.slow']
      case 'services.call':
        if (params.method === 'demo.slow') {
          await new Promise((r) => setTimeout(r, 200))
        }
        return params.params ?? {}
      case 'services.cancel':
        return true
      case 'events.emit':
        broadcastEvent(String(params.topic), 'myide', params.data)
        return true
      case 'tray.list':
        return { backend: 'noop', available: false, apps: [] }
      case 'tray.get':
      case 'tray.set':
        return {
          app: String(params.app ?? 'myide'),
          active: true,
          dynamic: true,
          backend: 'noop',
          available: false,
          tray: { title: params.title ?? 'My IDE' },
        }
      case 'shortcuts.capabilities':
        return {
          available: true,
          backend: 'kglobalaccel',
          features: { register: true, hold: true, capture: false, mouse: false, scancodes: false },
        }
      case 'shortcuts.list':
        return []
      case 'permissions.query':
        return { name: params.name, state: 'prompt', declared: false }
      case 'permissions.request':
        return { id: 'req-1', name: params.name, status: 'pending' }
      case 'storage.info':
        return {
          app: 'myide',
          runtime: 'process',
          containerized: false,
          appFolders: {
            data: '/tmp/ak/myide/data',
            config: '/tmp/ak/myide/config',
            cache: '/tmp/ak/myide/cache',
            logs: '/tmp/ak/myide/logs',
          },
          userFolders: {
            downloads: '/home/u/Downloads',
            documents: '/home/u/Documents',
            desktop: null,
          },
        }
      case 'storage.getUserFolder':
        return `/home/u/${String(params.name)}`
      case 'storage.getAppFolder':
        return `/tmp/ak/myide/${String(params.name)}`
      case 'system.info':
        return {
          os: 'linux',
          arch: 'x86_64',
          locale: 'ru-RU',
          locales: ['ru-RU', 'en-US'],
          graphicalSession: true,
          sessionType: 'wayland',
          desktop: 'KDE',
        }
      case 'system.capabilities':
        return {
          graphicalSession: true,
          capabilities: {
            storage: {
              available: true,
              osSupported: true,
              adapterAvailable: true,
              permitted: true,
              backend: 'xdg-dirs',
              permissions: ['storage.appFolders', 'storage.userFolders'],
              grantedPermissions: ['storage.appFolders'],
            },
          },
        }
      case 'dialogs.pickDirectory':
        return { canceled: false, path: '/tmp/project' }
      case 'dialogs.openFiles':
        return { canceled: false, paths: ['/tmp/a.txt', '/tmp/b.txt'] }
      case 'dialogs.saveFile':
        return { canceled: false, path: '/tmp/out.pdf' }
      case 'shell.openExternal':
      case 'shell.openPath':
      case 'shell.showItemInFolder':
      case 'shell.trashItem':
        return true
      case 'launch.info':
        return {
          app: (params.app as string | undefined) ?? 'myide',
          instanceId: (params.app as string | undefined) ?? 'myide',
          startedAt: 1700000000000,
          protocols: ['projector'],
          initial: {
            id: 'launch-1',
            app: 'myide',
            coldStart: true,
            receivedAt: 1700000000001,
            url: 'projector://open?path=/tmp/demo',
          },
        }
      case 'launch.isProtocolRegistered':
        return {
          app: (params.app as string | undefined) ?? 'myide',
          scheme: params.scheme,
          registered: true,
        }
      case 'launch.registerProtocol':
      case 'launch.unregisterProtocol':
        return {
          id: params.id,
          scheme: params.scheme,
          registered: method === 'launch.registerProtocol',
          changed: true,
        }
      case 'launch.dispatch':
        return {
          id: 'launch-2',
          app: params.id,
          coldStart: false,
          openedBrowser: false,
        }
      case 'secrets.get':
        return params.name === 'key' ? 'fixture' : null
      case 'secrets.set':
        return params.name === 'key' && params.value === 'fixture'
      case 'secrets.available':
      case 'secrets.delete':
      case 'notifications.show':
      case 'notifications.close':
      case 'shortcuts.register':
      case 'shortcuts.unregister':
      case 'tray.clear':
        return true
      case 'clients.list':
        return []
      case 'clients.pair':
        return {
          invitation: { hub: params.hub, route: 'a'.repeat(64), public: Array(32).fill(1) },
          qrDataUrl: 'data:image/png;base64,AAAA',
        }
      case 'clients.revoke':
        return true
      case 'clients.qr':
        return { dataUrl: `data:image/png;base64,${params.id}` }
      default:
        throw { code: RpcErrorCode.METHOD_NOT_FOUND, message: 'method not found' }
    }
  }

  const server = createServer(async (req, res) => {
    if (req.headers.authorization !== `Bearer ${expectedToken}`) {
      res.writeHead(401).end()
      return
    }
    let body = ''
    for await (const chunk of req.setEncoding('utf8')) body += chunk
    const msg = JSON.parse(body) as { id: number; method: string; params?: Record<string, unknown> }
    try {
      const result = await dispatch(msg.method, msg.params ?? {})
      res.writeHead(200, { 'Content-Type': 'application/json' })
      res.end(JSON.stringify({ jsonrpc: '2.0', id: msg.id, result }))
    } catch (err) {
      const e = err as { code?: number; message?: string }
      res.writeHead(200, { 'Content-Type': 'application/json' })
      res.end(
        JSON.stringify({
          jsonrpc: '2.0',
          id: msg.id,
          error: { code: e.code ?? -32603, message: e.message ?? 'internal error' },
        })
      )
    }
  })

  server.on('upgrade', (req: IncomingMessage, socket: Duplex) => {
    if (req.headers.authorization !== `Bearer ${expectedToken}`) {
      socket.write('HTTP/1.1 401 Unauthorized\r\n\r\n')
      socket.destroy()
      return
    }
    const key = req.headers['sec-websocket-key']
    const accept = createHash('sha1')
      .update(`${key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11`)
      .digest('base64')
    socket.write(
      'HTTP/1.1 101 Switching Protocols\r\n' +
        'Upgrade: websocket\r\n' +
        'Connection: Upgrade\r\n' +
        `Sec-WebSocket-Accept: ${accept}\r\n\r\n`
    )
    const client: WsClient = {
      socket,
      topics: new Set(),
      sendText(payload: string) {
        socket.write(encodeWsTextFrame(payload))
      },
    }
    wsClients.add(client)
    socket.on('close', () => wsClients.delete(client))

    attachWsDecoder(socket, (raw) => {
      const msg = JSON.parse(raw) as { id: number; method: string; params?: { topic?: string } }
      const topic = msg.params?.topic ?? ''
      if (msg.method === 'events.subscribe') {
        if (topic === 'forbidden') {
          client.sendText(
            JSON.stringify({
              jsonrpc: '2.0',
              id: msg.id,
              error: { code: RpcErrorCode.PERMISSION_DENIED, message: 'permission denied' },
            })
          )
          return
        }
        client.topics.add(topic)
        client.sendText(JSON.stringify({ jsonrpc: '2.0', id: msg.id, result: true }))
      } else if (msg.method === 'events.unsubscribe') {
        client.topics.delete(topic)
        client.sendText(JSON.stringify({ jsonrpc: '2.0', id: msg.id, result: true }))
      }
    })
  })

  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve))
  const address = server.address() as { port: number }
  const apiUrl = `http://127.0.0.1:${address.port}/api/v1/rpc`

  return {
    apiUrl,
    calls,
    leases,
    wsClients,
    broadcastEvent,
    async close() {
      for (const ws of wsClients) ws.socket.destroy()
      await new Promise<void>((resolve) => server.close(() => resolve()))
    },
  }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

describe('@akbuzat/sdk environment and credential resolution', () => {
  it('parses AKBUZAT_* environment variables and detects managed mode', () => {
    const env = readAkbuzatEnv({
      AKBUZAT_API: 'http://127.0.0.1:4000/api/v1/rpc',
      AKBUZAT_TOKEN: 'tok',
      AKBUZAT_APP_ID: 'myide',
      AKBUZAT_INSTANCE_ID: 'myide',
      AKBUZAT_SERVICE_TOKEN: 'svc',
      AKBUZAT_APP_URL: 'https://myide.ak.localhost:8443',
      AKBUZAT_APP_DOMAINS: 'myide.ak.localhost, *.ide.localhost',
      AKBUZAT_PORT: '8080',
    })
    assert.equal(env.isManaged, true)
    assert.equal(env.appId, 'myide')
    assert.equal(env.port, 8080)
    assert.deepEqual(env.appDomains, ['myide.ak.localhost', '*.ide.localhost'])
    assert.equal(isRunningInAkbuzat({ AKBUZAT_API: 'x' }), false)
  })

  it('connectOptional returns null when standalone and connects via runtimeDir client.json', () => {
    assert.equal(connectOptional({ env: {} }), null)
    const dir = mkdtempSync(join(tmpdir(), 'ak-sdk-test-'))
    try {
      writeFileSync(
        join(dir, 'client.json'),
        JSON.stringify({ url: 'http://127.0.0.1:9999/api/v1/rpc', token: 'op-secret' })
      )
      const client = AkbuzatClient.fromRuntimeDir(dir)
      assert.equal(client.apiUrl, 'http://127.0.0.1:9999/api/v1/rpc')
      client.close()
    } finally {
      rmSync(dir, { recursive: true, force: true })
    }
  })

  it('throws AkbuzatConfigError on missing or partial credentials', () => {
    assert.throws(() => createClient({ env: {} }), AkbuzatConfigError)
    assert.throws(() => createClient({ apiUrl: 'http://127.0.0.1/rpc' }), AkbuzatConfigError)
  })

  it('parses TCP port and Unix socket app endpoints', () => {
    assert.deepEqual(parseAppEndpoint('4123'), { type: 'tcp', host: '127.0.0.1', port: 4123 })
    assert.deepEqual(parseAppEndpoint('/tmp/app.sock'), { type: 'unix', socketPath: '/tmp/app.sock' })
    assert.deepEqual(parseAppEndpoint(undefined, { env: { AKBUZAT_PORT: '5000' } }), {
      type: 'tcp',
      host: '127.0.0.1',
      port: 5000,
    })
    assert.deepEqual(parseAppEndpoint(undefined, { defaultPort: 3030, env: {} }), {
      type: 'tcp',
      host: '127.0.0.1',
      port: 3030,
    })
  })
})

describe('@akbuzat/sdk RPC client, leases, events, tray, and backward compatibility', () => {
  it('covers all API namespaces and structured error handling', async () => {
    const daemon = await startMockDaemon()
    const client = createClient({
      apiUrl: daemon.apiUrl,
      token: 'test-token',
      appId: 'myide',
    })
    try {
      assert.deepEqual(await client.api.methods(), ['api.methods', 'self.get', 'apps.list'])
      assert.equal((await client.api.schema()).version, 1)
      assert.equal((await client.self.get()).app, 'myide')
      assert.equal((await client.permissions.query('notifications.show')).state, 'prompt')
      assert.equal(
        (await client.permissions.request('notifications.show', { reason: 'Notify' })).status,
        'pending'
      )
      assert.deepEqual(await client.apps.list(), ['myide', 'postgres'])
      assert.equal((await client.desktop.install('myide')).installed, true)
      assert.equal((await client.apps.open('myide')).id, 'myide')
      assert.equal(
        (await client.apps.open('myide', { path: '/settings', mode: 'tab' })).url,
        'https://myide.ak.localhost/settings'
      )
      const win = await client.windows.open({ path: '/editor', mode: 'app', width: 1280, height: 900 })
      assert.equal(win.url, 'https://myide.ak.localhost/editor')
      assert.equal(win.mode, 'app')
      assert.equal(win.fallback, false)
      assert.deepEqual(trayActions.openWindow('/editor'), { type: 'open_window', path: '/editor' })
      assert.equal(
        await client.notifications.show({
          id: 'job-win',
          title: 'Done',
          action: { type: 'open_window', path: '/jobs/42' },
        }),
        true
      )
      const pwr = await client.power.inhibit('Training', { ttl: 300 })
      assert.equal(pwr.backend, 'systemd-logind')
      assert.equal((await client.power.list()).length, 1)
      assert.equal((await client.power.renew(pwr.id)).id, pwr.id)
      assert.equal(await client.power.release(pwr.id), true)
      assert.equal((await client.desktop.uninstall('myide')).installed, false)
      assert.equal((await client.apps.start('myide')).running, true)
      assert.equal((await client.apps.stop('myide')).running, false)
      assert.equal((await client.apps.logs('myide', 50)).lines.length, 1)
      const metrics = await client.apps.metrics('myide')
      assert.equal(metrics.available, true)
      assert.equal(metrics.cpuPercent, 12.5)
      assert.equal(metrics.processCount, 2)
      assert.equal((await client.apps.add({ id: 'spa', runtime: 'static', static: { spa: true } })).added, true)
      assert.equal((await client.apps.remove('spa')).removed, true)
      assert.equal((await client.config.reload()).reloaded, true)

      assert.equal((await client.autostart.run()).started, true)
      assert.equal((await client.autostart.set({ id: 'postgres', enabled: true, restart: 'on-failure' })).restart, 'on-failure')
      const waited = await client.autostart.wait({ pollIntervalMs: 10, timeoutMs: 2000 })
      assert.equal(waited.running, false)

      assert.deepEqual(await client.services.list(), ['echo.copy', 'demo.slow'])
      assert.deepEqual(await client.services.call('echo.copy', { hello: 'world' }), { hello: 'world' })

      const qr = await client.clients.qr('phone')
      assert.equal(qr.dataUrl, 'data:image/png;base64,phone')
      const paired = await client.clients.pair({
        id: 'phone',
        hub: 'ws://127.0.0.1:4181',
        publicKey: 'b'.repeat(64),
      })
      assert.equal(paired.invitation.hub, 'ws://127.0.0.1:4181')
      assert.equal(await client.clients.revoke('phone'), true)

      const trayState = await client.tray.set({
        title: 'My IDE',
        icon: trayIconFromPngBuffer(new Uint8Array([1, 2, 3])),
        items: [
          trayItem('open', 'Open', { action: trayActions.openUrl('/') }),
          traySeparator(),
          trayItem('sync', 'Sync'),
        ],
      })
      assert.equal(trayState.active, true)
      assert.equal(await client.tray.clear(), true)
      assert.equal(await client.secrets.available(), true)
      assert.equal(await client.secrets.set('key', 'fixture'), true)
      assert.equal(await client.secrets.get('key'), 'fixture')
      assert.equal(await client.secrets.get('missing'), null)
      assert.equal(await client.secrets.delete('key'), true)
      const storageInfo = await client.storage.info()
      assert.equal(storageInfo.app, 'myide')
      assert.equal(storageInfo.containerized, false)
      assert.equal(storageInfo.appFolders?.data, '/tmp/ak/myide/data')
      assert.equal(await client.storage.getUserFolder('downloads'), '/home/u/downloads')
      assert.equal(await client.storage.getAppFolder('data'), '/tmp/ak/myide/data')
      const systemInfo = await client.system.info()
      assert.equal(systemInfo.os, 'linux')
      assert.equal(systemInfo.locale, 'ru-RU')
      assert.equal(systemInfo.graphicalSession, true)
      const systemCaps = await client.system.capabilities()
      assert.equal(systemCaps.graphicalSession, true)
      assert.equal(systemCaps.capabilities.storage.available, true)
      assert.deepEqual(await client.dialogs.pickDirectory({ title: 'Project' }), {
        canceled: false,
        path: '/tmp/project',
      })
      assert.deepEqual(await client.dialogs.openFiles({ multiple: true }), {
        canceled: false,
        paths: ['/tmp/a.txt', '/tmp/b.txt'],
      })
      assert.deepEqual(await client.dialogs.saveFile({ defaultName: 'out.pdf' }), {
        canceled: false,
        path: '/tmp/out.pdf',
      })
      assert.equal(await client.shell.openExternal('https://example.com'), true)
      assert.equal(await client.shell.openPath('/tmp/out.pdf'), true)
      assert.equal(await client.shell.showItemInFolder('/tmp/out.pdf'), true)
      assert.equal(await client.shell.trashItem('/tmp/out.pdf'), true)
      assert.equal((await client.launch.info()).app, 'myide')
      assert.equal((await client.launch.isProtocolRegistered('projector')).registered, true)
      assert.equal((await client.launch.registerProtocol('myide', 'projector')).registered, true)
      assert.equal((await client.launch.unregisterProtocol('myide', 'projector')).registered, false)
      assert.equal(
        (await client.launch.dispatch({ id: 'myide', url: 'projector://open?path=/tmp/demo' })).app,
        'myide'
      )
      assert.equal(await client.notifications.show({ id: 'job', title: 'Done', action: { type: 'open_url', path: '/jobs' } }), true)
      assert.equal(await client.notifications.close('job'), true)
      assert.equal((await client.shortcuts.capabilities()).backend, 'kglobalaccel')
      assert.equal((await client.shortcuts.capabilities()).features.hold, true)
      assert.deepEqual(await client.shortcuts.list(), [])
      assert.equal(await client.shortcuts.register({ id: 'palette', keys: 'Ctrl+Alt+Space', mode: 'hold' }), true)
      assert.equal(await client.shortcuts.unregister('palette'), true)

      await assert.rejects(
        () => client.apps.get('missing'),
        (err: unknown) => {
          assert.ok(isAkbuzatRpcError(err, RpcErrorCode.NOT_FOUND))
          assert.equal((err as AkbuzatRpcError).isNotFound, true)
          return true
        }
      )

      // Legacy akbuzat(env) shim compatibility check
      const legacy = legacyAkbuzat({ AKBUZAT_API: daemon.apiUrl, AKBUZAT_TOKEN: 'test-token' })
      assert.deepEqual(await legacy.services.call('echo.copy', { ok: true }), { ok: true })
      legacy.close()
    } finally {
      client.close()
      await daemon.close()
    }
  })

  it('manages lifecycle leases with auto-renewal, withHold, and async dispose', async () => {
    const daemon = await startMockDaemon()
    const client = akbuzat({ AKBUZAT_API: daemon.apiUrl, AKBUZAT_TOKEN: 'test-token' })
    try {
      const value = await client.lifecycle.withHold(
        'Build',
        async (lease) => {
          assert.equal(lease.released, false)
          assert.equal((await client.lifecycle.list()).length, 1)
          // TTL = 1s -> renews at ~333ms
          await new Promise((r) => setTimeout(r, 450))
          const stored = daemon.leases.get(lease.id)
          assert.ok(stored && stored.renewals >= 1, 'expected automatic renewal')
          return 42
        },
        1
      )
      assert.equal(value, 42)
      assert.equal(daemon.leases.size, 0)

      {
        await using lease = await client.lifecycle.hold('DisposeTest', { ttl: 10 })
        assert.equal(daemon.leases.has(lease.id), true)
      }
      assert.equal(daemon.leases.size, 0)
    } finally {
      client.close()
      await daemon.close()
    }
  })

  it('multiplexes WebSocket subscriptions, supports async stream, tray.onAction, and auto-reconnect', async () => {
    const daemon = await startMockDaemon()
    const client = createClient({
      apiUrl: daemon.apiUrl,
      token: 'test-token',
      appId: 'myide',
      reconnectDelayMs: 30,
    })
    try {
      const receivedA: unknown[] = []
      const hotkeys: string[] = []
      const subShortcut = await client.shortcuts.onAction((ev) => hotkeys.push(ev.id))
      daemon.broadcastEvent('shortcuts.action.myide', '@shortcuts', {
        app: 'myide', shortcut: 'palette', id: 'palette.toggle', data: null,
      })
      const trayEvents: unknown[] = []

      const subA = await client.events.subscribe('demo.a', (ev) => receivedA.push(ev.data))
      const subTray = await client.tray.onAction((ev) => trayEvents.push(ev))

      // Multiplexed onto a single WebSocket connection!
      assert.equal(daemon.wsClients.size, 1)

      await client.events.emit('demo.a', { step: 1 })
      daemon.broadcastEvent('tray.action.myide', '@tray', {
        app: 'myide',
        kind: 'menu',
        id: 'sync',
      })
      await new Promise((r) => setTimeout(r, 40))

      assert.deepEqual(receivedA, [{ step: 1 }])
      assert.equal(trayEvents.length, 1)
      assert.deepEqual(hotkeys, ['palette.toggle'])
      subShortcut.close()

      // Force disconnect -> verify auto-reconnect & re-subscribe
      for (const ws of daemon.wsClients) ws.socket.destroy()
      await new Promise((r) => setTimeout(r, 120))
      assert.equal(daemon.wsClients.size, 1)

      await client.events.emit('demo.a', { step: 2 })
      await new Promise((r) => setTimeout(r, 40))
      assert.deepEqual(receivedA, [{ step: 1 }, { step: 2 }])

      // Async iterable stream
      const streamController = new AbortController()
      const iter = client.events.stream<{ n: number }>('demo.stream', {
        signal: streamController.signal,
      })
      const nextPromise = iter.next()
      await new Promise((r) => setTimeout(r, 30))
      await client.events.emit('demo.stream', { n: 7 })
      const first = await nextPromise
      assert.equal(first.done, false)
      assert.deepEqual(first.value?.data, { n: 7 })
      streamController.abort()
      await iter.return()

      // Permission denied on subscribe rejects cleanly
      await assert.rejects(
        () => client.events.subscribe('forbidden', () => {}),
        (err: unknown) => isAkbuzatRpcError(err, RpcErrorCode.PERMISSION_DENIED)
      )

      subA.close()
      subTray.close()
    } finally {
      client.close()
      await daemon.close()
    }
  })

  it('cancels service call when AbortSignal fires and surfaces HTTP 401 as AkbuzatTransportError', async () => {
    const daemon = await startMockDaemon()
    const client = createClient({ apiUrl: daemon.apiUrl, token: 'test-token' })
    const badClient = createClient({ apiUrl: daemon.apiUrl, token: 'wrong-token' })
    try {
      await assert.rejects(
        () => badClient.apps.list(),
        (err: unknown) => err instanceof AkbuzatTransportError && err.status === 401
      )

      const ac = new AbortController()
      const callPromise = client.services.call('demo.slow', {}, { operation: 'job-1', signal: ac.signal })
      setTimeout(() => ac.abort(new Error('user aborted')), 25)
      await assert.rejects(() => callPromise)
      await new Promise((r) => setTimeout(r, 40))
      assert.ok(
        daemon.calls.some((c) => c.method === 'services.cancel' && c.params.id === 'job-1'),
        'expected services.cancel to be sent on abort'
      )
    } finally {
      client.close()
      badClient.close()
      await daemon.close()
    }
  })
})

describe('@akbuzat/sdk service provider helpers', () => {
  it('verifies service tokens in constant time and handles Web Fetch & STDIO requests', async () => {
    assert.equal(verifyServiceToken('Bearer secret-123', 'secret-123'), true)
    assert.equal(verifyServiceToken('Bearer wrong-1234', 'secret-123'), false)
    assert.equal(verifyServiceToken(undefined, 'secret-123'), false)
    assert.equal(isHealthCheckPath('/healthz?check=1'), true)
    assert.equal(isHealthCheckPath('/api'), false)

    const handler = createServiceHandler(
      {
        echo: (params: { text: string }) => ({ echoed: params.text }),
        fail: () => {
          throw new AkbuzatRpcError(RpcErrorCode.INVALID_PARAMS, 'bad input')
        },
      },
      { serviceToken: 'svc-tok' }
    )

    // Unauthorized
    const forbidden = await handler.handleRequest(
      new Request('http://127.0.0.1/rpc', {
        method: 'POST',
        body: JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'echo', params: { text: 'hi' } }),
      })
    )
    assert.equal(forbidden.status, 403)

    // Authorized success
    const ok = await handler.handleRequest(
      new Request('http://127.0.0.1/rpc', {
        method: 'POST',
        headers: { Authorization: 'Bearer svc-tok' },
        body: JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'echo', params: { text: 'hi' } }),
      })
    )
    assert.equal(ok.status, 200)
    assert.deepEqual(await ok.json(), { jsonrpc: '2.0', id: 1, result: { echoed: 'hi' } })

    // Custom RPC error propagation
    const rpcErr = await handler.handleRequest(
      new Request('http://127.0.0.1/rpc', {
        method: 'POST',
        headers: { Authorization: 'Bearer svc-tok' },
        body: JSON.stringify({ jsonrpc: '2.0', id: 2, method: 'fail', params: {} }),
      })
    )
    assert.deepEqual(await rpcErr.json(), {
      jsonrpc: '2.0',
      id: 2,
      error: { code: RpcErrorCode.INVALID_PARAMS, message: 'bad input' },
    })

    // STDIO service helper
    let out = ''
    async function* fakeStdin() {
      yield JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'copy', params: { x: 1 } }) + '\n'
    }
    const stdioRes = await runStdioService(
      { copy: (p) => p },
      {
        stdin: fakeStdin(),
        stdout: { write: (chunk: string) => { out += chunk } },
      }
    )
    assert.deepEqual(stdioRes, { jsonrpc: '2.0', id: 1, result: { x: 1 } })
    assert.deepEqual(JSON.parse(out.trim()), { jsonrpc: '2.0', id: 1, result: { x: 1 } })
  })
})

it('extends only the default dialog deadline and respects explicit timeouts', async (t) => {
  const timeout = t.mock.method(AbortSignal, 'timeout', () => new AbortController().signal)
  const options = {
    apiUrl: 'http://127.0.0.1/rpc',
    token: 'test-token',
    fetch: async () => Response.json({ result: {} }),
  }
  const client = createClient(options)
  await client.api.methods()
  await client.dialogs.openFiles()
  await createClient({ ...options, timeoutMs: 7000 }).dialogs.saveFile()
  assert.deepEqual(timeout.mock.calls.map(call => call.arguments[0]), [60_000, 330_000, 7000])
})
