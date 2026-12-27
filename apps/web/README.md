# Akbuzat Client (Vue + FEOD + Vite+ + Bun)

Веб-клиент для Акбузата с двумя контурами (по архитектуре и дизайн-системе Projector), обслуживаемый напрямую самим Rust-демоном Акбузата (`crates/akbuzat-daemon/src/api/ui.rs`) без промежуточного JS-сервера:

- **Панель оператора (`/`)** — работает напрямую с `/api/v1/session` (`HttpOnly; SameSite=Strict` cookie + строгая проверка `Host`/`Origin`/`Sec-Fetch-Site`) и `/api/v1/rpc` (HTTP POST JSON-RPC 2.0 + нативный браузерный WebSocket для `events.subscribe`): приложения и удержания (`lifecycle.*`), сервисы (`services.call`/`cancel`), потоковые события, управление удалёнными клиентами (`clients.list`/`pair`/`revoke`/`qr`), RPC-инспектор и `api.schema`.
- **Удалённый Hub-клиент (`/remote.html`)** — автономное E2EE SPA-приложение, работающее напрямую с `akbuzat hub serve` поверх WebSocket с протоколом `Noise_KK_25519_ChaChaPoly_BLAKE2s` (prologue `akbuzat/rpc/v1`).

## Структура FEOD (`feod.config.mjs`)

- `packages/core` (`libraryLayers`) — browser-compatible протокол JSON-RPC 2.0, валидация, чистая TS-реализация `Noise_KK_25519_ChaChaPoly_BLAKE2s`, реестр команд и темы.
- `packages/client` (`app → pages → modules → common`, `transitModules: ["ui"]`) — Vue 3 интерфейс, дизайн-токены (`dark`/`light`/`contrast`), сквозной лист `modules/ui` и реестр иконок `AppIcon`.

## Запуск

### Встроенный режим (обслуживает сам Rust-демон)

```bash
cd apps/web
vp install
vp run build
cd ../..

export AKBUZAT_RUNTIME=$(mktemp -d /tmp/ak.XXXXXXXX)
scripts/run "$AKBUZAT_RUNTIME"
```

После запуска интерфейс доступен прямо у демона:

- через Caddy: `https://ui.ak.localhost:8443/` и `https://ui.ak.localhost:8443/remote.html`
- либо по loopback HTTP-порту из `$AKBUZAT_RUNTIME/client.json` (поле `url` без `/api/v1/rpc`).

В карточке приложения кнопка **Разрешения** открывает список запрошенных
прав и параметры запуска. Доступны выбор конкретных приложений, подтверждение
`admin` по ID и отзыв прав. Сохранение останавливает приложение.
[Описание прав и RPC](../../docs/api.md#подтверждение-и-отзыв).

Для получения токена из системного хранилища выполните `akbuzat operator-token`. Каталог статики можно переопределить переменной `AKBUZAT_UI_DIR`.

### Режим разработки (`vp dev`)

```bash
cd apps/web
AKBUZAT_RUNTIME="$AKBUZAT_RUNTIME" vp dev
```

`vite.config.ts` проксирует `/api/v1` (HTTP и WebSocket) напрямую на запущенный Rust-демон (`http://127.0.0.1:4188`).

## Проверки

```bash
vp run architecture   # FEOD-границы, циклы, размеры файлов и правила плагина
vp run types          # tsc + @vue/content-mapper по .ts и .vue
vp lint               # Oxlint + type-aware + FEOD
vp test run           # unit-тесты и живой interop с Rust-демоном, UI-модулем и Hub
vp run check          # полный gate: architecture → types → tests → build
```
