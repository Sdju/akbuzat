# `@akbuzat/sdk`

Официальный TypeScript/JavaScript SDK для интеграции локальных веб-приложений, сервисов и операторских скриптов с [Akbuzat](../../README.md).

- **Ноль внешних зависимостей** (работает на встроенных API Node.js 22+, Bun, Deno).
- **Типизированные методы API v1**, включая [глобальные сочетания](../../docs/api.md#глобальные-сочетания) через `api.shortcuts`.
- **Автоопределение окружения**: работает как внутри приложения (`AKBUZAT_API`/`AKBUZAT_TOKEN`), так и в режиме оператора (системное хранилище, `AKBUZAT_RUNTIME` и CLI `akbuzat` в `PATH`) или автономно (`connectOptional()`).
- **Мультиплексированный WebSocket** для событий с автоматическим переподключением и `for await` стримингом.
- **Умные удержания (leases)**: автопродление каждые `ttl / 3`, `AbortSignal`, `withHold()` и `await using`.
- **Помощники для сервисов**: готовые обработчики HTTP-сервисов (`node:http` и Web Fetch `Request`/`Response`) с constant-time проверкой `AKBUZAT_SERVICE_TOKEN`, а также `runStdioService()` и `parseAppEndpoint()`.

> **Безопасность:** SDK предназначен только для серверного кода (backend/CLI). Никогда не передавайте `AKBUZAT_TOKEN`, `AKBUZAT_SERVICE_TOKEN` или вывод `akbuzat operator-token` в браузер.

## Установка и сборка

Локально из репозитория:

```bash
npm install file:./sdk/ts
```

Сборка и проверка внутри `sdk/ts`:

```bash
npm run build
npm test
```

## Быстрый старт в веб-приложении

```ts
import { createServer } from 'node:http'
import {
  connectOptional,
  createServiceHandler,
  isHealthCheckPath,
  parseAppEndpoint,
  trayActions,
  trayItem,
  traySeparator,
  writeHealthResponse,
} from '@akbuzat/sdk'

// Подключается автоматически под Akbuzat, возвращает null при обычном локальном запуске
const ak = connectOptional()

// HTTP-сервис с timing-safe проверкой AKBUZAT_SERVICE_TOKEN
const rpcService = createServiceHandler({
  identity: async () => (ak ? await ak.self.get() : { standalone: true }),
})

const server = createServer(async (req, res) => {
  if (isHealthCheckPath(req.url)) return writeHealthResponse(res)
  if (req.url === '/rpc') return rpcService.handleNodeHttp(req, res)
  res.writeHead(200, { 'Content-Type': 'text/plain; charset=utf-8' })
  res.end(`Hello from ${ak?.appId ?? 'standalone'}!`)
})

const endpoint = parseAppEndpoint()
if (endpoint.type === 'tcp') {
  server.listen(endpoint.port, endpoint.host)
} else {
  server.listen(endpoint.socketPath)
}

// Интеграция с треем (при наличии разрешения tray.manage)
if (ak) {
  await ak.tray.set({
    title: 'My App',
    tooltip: 'Готово к работе',
    items: [
      trayItem('open', 'Открыть', { action: trayActions.openUrl('/') }),
      trayItem('sync', 'Синхронизировать'),
      traySeparator(),
      trayItem('stop', 'Остановить', { action: trayActions.appStop() }),
    ],
  })
  await ak.tray.onAction((ev) => {
    if (ev.id === 'sync') console.log('Запрошена синхронизация')
  })
}
```

## Удержание процесса на время фоновых задач

```ts
import { createClient } from '@akbuzat/sdk'

const ak = createClient()

// Вариант 1: withHold (автоматически продлевает и освобождает в finally)
await ak.lifecycle.withHold('Project build', async (lease) => {
  await runBuild({ signal: lease.signal })
}, { ttl: 60 })

// Вариант 2: Explicit Resource Management (`await using`)
{
  await using lease = await ak.lifecycle.hold('Indexing', 30)
  await indexFiles(lease.signal)
}
```

## Вызов сервисов и отмена через `AbortSignal`

```ts
const controller = new AbortController()
const result = await ak.services.call<{ value: string }>(
  'echo.copy',
  { value: 'hello' },
  { signal: controller.signal }
)
```

Если вызвать `controller.abort()`, SDK автоматически отправит `services.cancel` с тем же `operation` ID.

## Подписки на события (callback и `for await`)

```ts
// Callback (все темы мультиплексируются в один WebSocket с авто-переподключением)
const sub = await ak.events.subscribe<{ ok: boolean }>('demo.done', (event) => {
  console.log(event.source, event.data)
})
sub.close()

// AsyncIterable
for await (const event of ak.events.stream('apps.lifecycle')) {
  console.log(event.data)
}
```

## STDIO-сервис в 3 строки

```ts
import { runStdioService } from '@akbuzat/sdk/service'

await runStdioService({
  copy: (params) => params,
})
```

## Режим оператора

```ts
import { AkbuzatClient } from '@akbuzat/sdk'

// Получает токен через локальный CLI для указанного runtime
const op = AkbuzatClient.fromRuntimeDir('/path/to/runtime')
const apps = await op.apps.list()
await op.apps.add({
  id: 'docs',
  runtime: 'static',
  cwd: '/path/to/docs',
  static: { root: 'dist', spa: true },
})
op.close()
```
