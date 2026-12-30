# SDK для интеграции с Akbuzat

Akbuzat предоставляет три официальных SDK-пакета с единой моделью API v1, автоопределением окружения, управлением удержаниями (`lifecycle`), потоковыми событиями по WebSocket, системным треем (`tray`) и готовыми помощниками для реализации HTTP/STDIO сервисов.

| Экосистема | Пакет | Расположение | Зависимости | Документация |
| --- | --- | --- | --- | --- |
| **TypeScript / JavaScript** (Node 22+, Bun, Deno) | `@akbuzat/sdk` | [sdk/ts/](../sdk/ts/) | 0 runtime-зависимостей | [sdk/ts/README.md](../sdk/ts/README.md) |
| **Python** (3.10+, sync + asyncio) | `akbuzat` | [sdk/python/](../sdk/python/) | 0 runtime-зависимостей | [sdk/python/README.md](../sdk/python/README.md) |
| **Rust** (Tokio) | `akbuzat-sdk` | [crates/akbuzat-sdk/](../crates/akbuzat-sdk/) | Workspace crates | [crates/akbuzat-sdk/README.md](../crates/akbuzat-sdk/README.md) |

Для [глобальных сочетаний](api.md#глобальные-сочетания) во всех трёх SDK доступны методы `capabilities`, `list`, `register` (с опциональным `mode: "trigger" | "hold"`), `unregister` и подписка на события `shortcuts.action.<app_id>`.

## Ключевые возможности всех пакетов

1. **Автоопределение окружения и гибридный режим**:
   - Автоматически читают `AKBUZAT_API` + `AKBUZAT_TOKEN` внутри управляемого приложения или используют системное хранилище для `AKBUZAT_RUNTIME` в режиме оператора. В Python и TypeScript для этого требуется доверенный исполняемый файл `akbuzat` в `PATH`. Rust обращается к хранилищу напрямую.
   - `connectOptional()` (TS) / `connect_optional()` (Python) / `AkbuzatClient::try_from_env()` (Rust) возвращают `null`/`None`, если проект запущен автономно вне Akbuzat — код приложения работает одинаково в обоих режимах.
   - Разбор `{port}` / `{socket}` из аргументов командной строки и `AKBUZAT_PORT` через `parseAppEndpoint` / `parse_app_endpoint`.
2. **Методы API v1**:
   - `api.*` (`methods`, `describe`, `schema`) и `self.get`
   - [Запрос прав приложением](api.md#запрос-прав-приложением): в TypeScript — `api.permissions.query(name)`, `request(name, { reason })` и `onChange(handler)`; в Python (sync и asyncio) — `client.permissions.query(name)`, `request(name, reason=...)` и `subscribe_changes()`; в Rust — `permissions_query`, `permissions_request` и `permissions_subscribe_changes`.
   - `apps.*` (`list`, `get`, `start`, `stop`, `logs`, `metrics`, `add`, `remove`) и `config.reload`
   - [Системное меню](api.md#установка-в-системное-меню) для локального оператора. В TypeScript и Python (sync и asyncio) вызовите `client.desktop.install(id)`, `client.apps.open(id, opts)` и `client.desktop.uninstall(id)`. В Rust доступны `desktop_install`, `apps_open`, `apps_open_with` и `desktop_uninstall`.
   - [Открытие окон приложений](api.md#открытие-окон-приложений). В TypeScript доступны `client.windows.open(opts)` и `client.apps.open(id, opts)`; в Python (sync и asyncio) — `client.windows.open(...)` и `client.apps.open(id, ...)`; в Rust — `windows_open`, `windows_open_for` и `apps_open_with`.
   - `autostart.*` (`status`, `run`, `set` + удобный `wait`)
   - `lifecycle.*` (`hold` с опцией `preventSleep`, `renew`, `release`, `list` + автопродление каждые `ttl / 3` и RAII/context-manager)
   - [Предотвращение сна](api.md#предотвращение-сна-power). В TypeScript доступны `client.power.inhibit(reason, opts)`, `renew(id, app?)`, `release(id, app?)` и `list(app?)`; в Python (sync и asyncio) — `client.power.inhibit(...)`, `renew(...)`, `release(...)` и `list(...)`; в Rust — `power_inhibit`, `power_renew`, `power_release`, `power_list` и `lifecycle_hold_with_sleep`.
   - `services.*` (`list`, `call`, `cancel`, отмена через `AbortSignal` в TS)
   - `events.*` (`emit`, `subscribe`, `unsubscribe`, потоковое чтение по WebSocket)
   - [Секреты приложений](api.md#секреты-приложений). В TypeScript и Python (sync и asyncio) доступны `client.secrets.available()`, `get(name)`, `set(name, value)` и `delete(name)`. В Rust используйте `secrets_available`, `secrets_get`, `secrets_set` и `secrets_delete`. Отсутствие записи при чтении обозначается `null` в TypeScript и `None` в Python и Rust.
   - [Каталоги хранения](api.md#каталоги-хранения). В TypeScript доступны `client.storage.info()`, `getUserFolder(name)` и `getAppFolder(name)`; в Python (sync и asyncio) — `client.storage.info()`, `get_user_folder(name)` и `get_app_folder(name)`; в Rust — `storage_info`, `storage_get_user_folder` и `storage_get_app_folder`.
   - [Сведения о системе и возможности сессии](api.md#сведения-о-системе-и-возможности-сессии). В TypeScript и Python (sync и asyncio) доступны `client.system.info()` и `client.system.capabilities()`; в Rust — `system_info` и `system_capabilities`.
   - [Нативные диалоги](api.md#нативные-диалоги). В TypeScript доступны `client.dialogs.pickDirectory(opts)`, `openFiles(opts)` и `saveFile(opts)`; в Python (sync и asyncio) — `client.dialogs.pick_directory(...)`, `open_files(...)` и `save_file(...)`; в Rust — `dialogs_pick_directory`, `dialogs_open_files` и `dialogs_save_file`.
   - [Открытие ссылок и файлов](api.md#открытие-ссылок-и-файлов). В TypeScript доступны `client.shell.openExternal(url)`, `openPath(path)`, `showItemInFolder(path)` и `trashItem(path)`; в Python (sync и asyncio) — `client.shell.open_external(url)`, `open_path(path)`, `show_item_in_folder(path)` и `trash_item(path)`; в Rust — `shell_open_external`, `shell_open_path`, `shell_show_item_in_folder` и `shell_trash_item`.
   - [Повторный запуск и URL-схемы](api.md#повторный-запуск-и-url-схемы). В TypeScript доступны `client.launch.info(app?)`, `isProtocolRegistered(scheme, app?)`, `registerProtocol(id, scheme)`, `unregisterProtocol(id, scheme)`, `dispatch(params)` и подписка `onLaunch(handler)`; в Python (sync и asyncio) — `client.launch.info`, `is_protocol_registered`, `register_protocol`, `unregister_protocol` и `dispatch`; в Rust — `launch_info`, `launch_is_protocol_registered`, `launch_register_protocol`, `launch_unregister_protocol`, `launch_dispatch` и `launch_subscribe`.
   - [Глобальные сочетания](api.md#глобальные-сочетания). В TypeScript доступны `client.shortcuts.capabilities()`, `list()`, `register({ id, keys, mode })`, `unregister(id)` и `onAction(handler)`; в Python (sync и asyncio) — `client.shortcuts.capabilities()`, `list()`, `register(id, keys, mode=...)`, `unregister(id)` и `subscribe_actions()`; в Rust — `shortcuts_capabilities`, `shortcuts_list`, `shortcuts_register`, `shortcuts_register_with_mode`, `shortcuts_unregister` и `shortcuts_subscribe`.
   - [Системные уведомления](api.md#системные-уведомления) в Linux. TypeScript — `api.notifications.show({ id, title, body, action })` и `api.notifications.close(id)`. Python (sync и asyncio) — `client.notifications.show(id, title, body=..., path=...)` и `client.notifications.close(id)`. Rust — `client.notifications_show(&message)` с типом `akbuzat_sdk::Notification` и `client.notifications_close(id)`.
   - `tray.*` (`list`, `get`, `set`, `clear`, `onAction` / `subscribe_actions`, хелперы для PNG-иконок и меню)
   - `clients.*` (`list`, `pair`, `revoke`, `qr`)
3. **Готовые адаптеры для поставщиков сервисов**:
   - Constant-time проверка заголовка `Authorization: Bearer <AKBUZAT_SERVICE_TOKEN>` (защита от прямых запросов через прокси).
   - Лимит размера тела (1 МиБ) и стандартная диспетчеризация JSON-RPC 2.0.
   - TS: `createServiceHandler()` (`node:http` и Web Fetch `Request`/`Response`), `runStdioService()`, `isHealthCheckPath()`.
   - Python: `ServiceRouter` с `asgi_app()` (FastAPI/Starlette/Uvicorn), `wsgi_app()` (Flask/Django) и `run_stdio_service()`.
   - Rust: `ServiceRouter` с `handle_http()` (Axum/Actix/Hyper) и `run_stdio()`.
4. **Структурированные ошибки**:
   - Разделение ошибок конфигурации (`AkbuzatConfigError`), транспорта (`AkbuzatTransportError`) и RPC-ошибок демона (`AkbuzatRpcError` с кодами `-32700..-32014` и предикатами `isPermissionDenied`, `isNotFound`, `isTimeout`, `isCancelled`).

## Сценарии интеграции

### 1. Подключение к существующему проекту (без ломки локального запуска)

Используйте опциональное подключение, чтобы ваш проект продолжал запускаться напрямую (`npm run dev`, `uvicorn`, `cargo run`), но при запуске под Akbuzat автоматически получал трей, удержания и события.

**TypeScript / Node.js:**

```ts
import { connectOptional, parseAppEndpoint } from '@akbuzat/sdk'

const ak = connectOptional()
const endpoint = parseAppEndpoint(process.argv[2], { defaultPort: 3000 })

if (ak) {
  await ak.tray.set({ title: 'My Project', tooltip: `URL: ${ak.env.appUrl}` })
}
```

**Python (FastAPI / Uvicorn):**

```python
from akbuzat import connect_optional_async, parse_app_endpoint

ak = connect_optional_async()
endpoint = parse_app_endpoint(default_port=8000)
```

**Rust (Tokio / Axum):**

```rust,no_run
use akbuzat_sdk::{parse_app_endpoint, AkbuzatClient};

let ak = AkbuzatClient::try_from_env()?;
let endpoint = parse_app_endpoint(std::env::args().nth(1).as_deref(), 3000)?;
```

### 2. Удержание процесса на время фоновой операции

В режиме `lifetime = "tabs"` демон останавливает приложение после закрытия последней вкладки. Чтобы долгая операция (сборка, экспорт, индексация, обучение модели) не оборвалась, оберните её в удержание:

- **TS**: `await ak.lifecycle.withHold('Build', async (lease) => { ... }, { ttl: 60 })` или `await using lease = await ak.lifecycle.hold('Build', 60)`.
- **Python**: `with ak.lifecycle.hold("Build", ttl=60) as lease:` или `async with await ak.lifecycle.hold("Build", ttl=60) as lease:`.
- **Rust**: `ak.with_hold("Build", 60, None, async { ... }).await?`.

### 3. Публикация собственного сервиса для других приложений

Зарегистрируйте сервис в `akbuzat.toml`:

```toml
[services.notes]
transport = "http"
app = "my-notes"
path = "/rpc"
methods = ["search"]
```

И подключите роутер из SDK на маршруте `/rpc` — проверка `AKBUZAT_SERVICE_TOKEN` и разбор JSON-RPC будут выполнены автоматически.

### 4. Минимальные права и безопасность

- Запрашивайте в `permissions` только необходимые права и подтверждайте их командой `akbuzat permissions approve <id>` (например, `["lifecycle.hold", "tray.manage", "services.echo.copy"]`).
- Никогда не передавайте `AKBUZAT_TOKEN`, `AKBUZAT_SERVICE_TOKEN` и вывод `akbuzat operator-token` в браузерный код или публичные логи.
- Для показа QR привязки Hub запрашивайте `clients.qr(id)` на сервере и отдавайте пользователю с заголовком `Cache-Control: no-store`.
