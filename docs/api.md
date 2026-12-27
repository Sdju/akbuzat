# API v1

Демон принимает JSON-RPC 2.0 с именованными параметрами. Один запрос на
HTTP POST, текстовый кадр WebSocket или строку STDIO. Для уведомления без
`id` ответ не отправляется. Пакеты запросов и позиционные параметры не
поддерживаются. Для потоковых подписок используйте WebSocket или STDIO.

## Оператор

После `cargo build --locked` запустите в Linux из корня проекта:

```sh
export AKBUZAT_RUNTIME=$(mktemp -d /tmp/ak.XXXXXXXX)
export PATH="$PWD/target/debug:$PATH"
scripts/run "$AKBUZAT_RUNTIME" &
daemon=$!
```

После готовности демона CLI читает URL и операторский токен из
`$AKBUZAT_RUNTIME/client.json`. Содержимое файла и секреты окружения нельзя
публиковать или передавать frontend. Для остановки демона выполните
`kill "$daemon"`.

```sh
akbuzat api methods
akbuzat api describe lifecycle.hold
akbuzat api schema --json
akbuzat apps list --json
akbuzat apps start myide
akbuzat apps get myide
akbuzat lifecycle hold --app myide --reason "Build" -- cargo build
akbuzat lifecycle list --app myide
akbuzat apps stop myide
```

Команды возвращают результат JSON, с глобальным флагом `--json` он занимает
одну строку. Каждая команда и подкоманда поддерживает `-h`/`--help` и
`--version`, а параметры подключения можно передавать не только через
переменные окружения, но и глобальными флагами `--runtime`, `--api` и `--token`.
Для произвольного метода JSON-RPC доступен `akbuzat call METHOD [--params JSON|--stdin]`.
Ошибки идут в stderr с ненулевым кодом выхода. Для полного конверта запроса и
ответа используйте `rpc`. При закрытии stdin клиент завершает соединение. Для
подписок оставьте stdin открытым.

```sh
echo '{"jsonrpc":"2.0","id":1,"method":"apps.list"}' | akbuzat rpc
```

## Приложение

Каждый запуск получает `AKBUZAT_APP_ID`, `AKBUZAT_INSTANCE_ID` (пока совпадают),
`AKBUZAT_API` с полным HTTP URL, `AKBUZAT_TOKEN` текущего запуска и отдельный
`AKBUZAT_SERVICE_TOKEN` для проверки входящих вызовов сервиса. CLI использует
переменные приложения приоритетно. Для вызова по имени добавьте каталог
бинарника в PATH перед запуском демона.

```sh
akbuzat self get
akbuzat lifecycle hold --reason "Indexing" -- ./index-project
akbuzat services call echo.copy --value hello
akbuzat services call echo.copy -p value=hello -P count=5
echo '{"count":5}' | akbuzat services call echo.copy --stdin
akbuzat events emit demo.done --data '{"ok":true}'
echo '{"ok":true}' | akbuzat events emit demo.done --stdin
```

HTTP и WebSocket используют заголовок `Authorization: Bearer <token>`.
HTTPS и WSS доступны через Caddy на `api.ak.localhost:8443/api/v1/rpc`.
Для локального HTTP применяется динамический порт из `AKBUZAT_API`.
В TUN исключите из проксирования и Fake-IP суффикс ak.localhost и loopback.
Пример из окружения приложения:

```sh
printf 'Authorization: Bearer %s\n' "$AKBUZAT_TOKEN" |
  curl --noproxy 127.0.0.1 -H @- -H 'Content-Type: application/json' \
    --data '{"jsonrpc":"2.0","id":1,"method":"self.get"}' "$AKBUZAT_API"
```

Для HTTPS замените URL, укажите `--noproxy api.ak.localhost` и
`--cacert` с путём к публичному корню тестового CA. WebSocket подключается
через GET с Upgrade по тому же пути. Один канал выполняет запросы по очереди.

### SDK-пакеты (TypeScript, Python, Rust)

Для удобной интеграции проектов доступны полноценные SDK-пакеты с покрытием всех
методов API v1, автоопределением окружения, WebSocket-подписками и помощниками
для HTTP/STDIO сервисов — подробнее в [руководстве по SDK](sdk.md).

Пример на TypeScript (`@akbuzat/sdk` или прямой импорт `./sdk/ts/akbuzat.ts`):

```ts
import { createClient } from '@akbuzat/sdk'

const api = createClient()
await api.lifecycle.withHold('Build', async (lease) => {
  await build({ signal: lease.signal })
}, { ttl: 60 })
```

Разрешение `lifecycle.hold` позволяет работать с удержаниями своего экземпляра.
Методы `lifecycle.hold`, `renew`, `release`, `list` используют общий префикс
`lifecycle.`. Для hold нужны причина reason и необязательное ttl в секундах
(1–3600, по умолчанию 60). Для renew и release нужен id удержания.
Оператор указывает также app. CLI с командой после `--` и SDK продлевают
удержание каждые TTL/3. CLI возвращает код команды. SDK сигнализирует об
ошибке продления через AbortSignal. При сбое связи TTL может истечь.

После закрытия последней вкладки активные удержания и вызовы HTTP-сервиса
откладывают остановку. После их окончания начинается отсрочка. Без снимков
расширения запуск из браузера или через apps.start может остаться активным
до явной остановки. Запуск только ради сервисного вызова автоматически
освобождается в режиме tabs. Режим manual не останавливается по таймеру.
Операторские apps.stop и остановка демона имеют приоритет над удержаниями.

### QR привязки Hub

Метод `clients.qr` возвращает PNG в виде Data URL. Для приложения требуется
разрешение `clients.qr.<id>` на конкретного клиента.
[Пример для SDK и CLI](hub.md#qr-для-показа-в-приложении).

## Сервисы и события

Примеры обоих поставщиков приведены в [akbuzat.toml](../akbuzat.toml).
`services.list` показывает разрешённые методы. Для `services.call` передайте
`{"method":"echo.copy","params":{"value":"hello"}}`. Поставщик получает метод
`copy` с объектом params. Для приложения требуется разрешение
`services.echo.copy`. Оператор может вызвать любой зарегистрированный метод.

- stdio запускает argv без shell на каждый вызов. Программа читает строку
  JSON-RPC из stdin, пишет один ответ в stdout и завершается. Логи идут в stderr.
- http запускает зарегистрированное TCP-приложение при необходимости.
  Оно должно проверять Bearer с AKBUZAT_SERVICE_TOKEN на своём пути RPC,
  поскольку этот путь доступен и напрямую. См. [server.mjs](../examples/demo-app/server.mjs).

Лимит ответа 1 МиБ. Бюджет вызова после запуска — 30 секунд. Для отмены
передайте `operation` в services.call (CLI `--operation job1`) и вызовите
`akbuzat services cancel job1` через другое соединение с тем же токеном.
Отмена доступна на этапе вызова поставщика. Она закрывает HTTP-запрос или
останавливает дочерний STDIO-процесс. Уже выполненные действия сохраняются.

Подписка `akbuzat events subscribe demo.done` сначала выводит подтверждение,
затем уведомления events.message с topic, source и data. В RPC доступны
events.subscribe, events.unsubscribe и events.emit. Разрешения на тему
выдаются отдельно, например `events.subscribe.demo.done` и `events.emit.demo.done`.
История не хранится. При переполнении очереди из 128 сообщений соединение
закрывается. Подписка не удерживает процесс.

Разрешения ограничивают вызовы через API. Приложения под тем же пользователем
ОС могут читать файлы демона. Прототип рассчитан на доверенные приложения.

## Системный трей

Akbuzat может управлять иконками и контекстными меню приложений в системном трее
без нативных биндингов на стороне самого приложения:

- **Linux**: D-Bus (`org.kde.StatusNotifierItem` + `com.canonical.dbusmenu`) без GTK и libappindicator.
- **Windows**: нативный Win32 `Shell_NotifyIconW` и `CreatePopupMenu`.
- **macOS**: кэшированный AppKit-помощник (`NSStatusBar`).
- Для отключения трея в headless-окружении укажите `[tray] enabled = false` в `akbuzat.toml`
  или переменную `AKBUZAT_NO_TRAY=1`.

### Декларативная настройка в `akbuzat.toml`

Иконка и меню из конфига работают даже когда процесс приложения остановлен
(действие `open_url` открывает адрес приложения и запускает его по запросу):

```toml
[[apps]]
id = "myide"
argv = ["node", "examples/demo-app/server.mjs", "{port}"]
cwd = "."
lifetime = "tabs"
grace_seconds = 5
permissions = ["lifecycle.hold", "tray.manage"]

[apps.tray]
title = "My IDE"
tooltip = "Рабочее пространство My IDE"
icon = "utilities-terminal"
click = { type = "open_url", path = "/" }
items = [
  { id = "open", label = "Открыть", action = { type = "open_url", path = "/" } },
  { id = "settings", label = "Настройки", action = { type = "open_url", path = "/settings" } },
  { separator = true },
  { id = "stop", label = "Остановить", action = { type = "app_stop" } },
]
```

Поддерживаемые действия (`action` и `click`): `open_url` (`path` должен начинаться с `/`),
`app_start`, `app_stop`, `app_restart` и `event` (`id`, опционально `data`).

### Динамическое управление через RPC, CLI и SDK

С разрешением `tray.manage` запущенное приложение может обновлять иконку (путь к файлу,
имя системной иконки или `{"pngBase64": "..."}`), `title`, `tooltip`, `status`
(`active`, `passive`, `attention`) и дерево `items` (включая `enabled`, `checked`,
`separator: true` и вложенные подменю `items`). После остановки приложения динамическое
состояние автоматически очищается и возвращается к декларативному (если оно задано).

```sh
akbuzat tray list
akbuzat tray get --app myide
akbuzat tray set --app myide --title "Сборка..." --status attention
akbuzat tray clear --app myide
```

События кликов с типом `event` доставляются в тему `tray.action.<app_id>`
(разрешение `tray.manage` автоматически даёт право подписки на собственную тему):

```ts
import {akbuzat} from './sdk/ts/akbuzat.ts'

const api = akbuzat(process.env)
await api.tray.set({
  title: 'My IDE',
  tooltip: 'Готово к работе',
  items: [
    {id: 'open', label: 'Открыть', action: {type: 'open_url', path: '/'}},
    {id: 'sync', label: 'Синхронизировать'},
    {separator: true},
    {id: 'stop', label: 'Остановить', action: {type: 'app_stop'}},
  ],
})
const sub = await api.tray.onAction((ev) => {
  if (ev.id === 'sync') console.log('Запрошена синхронизация')
})
```

## Автозагрузка и супервизия

Akbuzat имеет встроенную систему автозагрузки и контроля процессов/контейнеров при
инициализации демона — без настройки systemd/launchd/Windows Services.

### Настройка в `akbuzat.toml`

```toml
[autostart]
enabled = true          # можно отключить глобально или через AKBUZAT_NO_AUTOSTART=1 / --no-autostart
max_concurrency = 4     # максимум параллельных стартов независимых сервисов
retries = 2             # повторные попытки при ошибке на этапе инициализации
retry_delay_seconds = 2 # базовая пауза между повторными попытками

[[apps]]
id = "postgres"
runtime = "docker"
lifetime = "manual"
autostart = true
autostart_order = -10
restart = "on-failure"       # "no" | "on-failure" | "always"
restart_delay_seconds = 2    # экспоненциальный backoff до 60 с
max_restarts = 5             # опционально: лимит подряд идущих рестартов

[apps.container]
image = "postgres:16-alpine"
volumes = ["./pgdata:/var/lib/postgresql/data"]

[[apps]]
id = "grafana"
runtime = "docker"
depends_on = ["postgres"]    # поднимется автоматически после готовности postgres
autostart = true
autostart_delay_seconds = 1
restart = "on-failure"

[apps.container]
image = "grafana/grafana:latest"
port = 3000
```

- Независимые сервисы из автозагрузки стартуют параллельно (в пределах `max_concurrency`),
  а зависимости `depends_on` гарантированно поднимаются раньше зависимых приложений
  (даже если у самой зависимости `autostart = false`).
- При остановке демона приложения останавливаются в обратном топологическом порядке
  (сначала зависимые, затем зависимости).
- Если процесс или контейнер с `restart = "on-failure"` или `"always"` неожиданно
  завершился (не по команде `apps.stop` и не по таймеру `tabs`), супервизор автоматически
  перезапускает его с экспоненциальной задержкой и сбрасывает счётчик сбоев после 30 секунд
  стабильной работы.

### Управление через CLI и RPC

```sh
akbuzat autostart status
akbuzat autostart enable postgres --restart on-failure --max-restarts 5
akbuzat autostart disable postgres
akbuzat autostart policy grafana --restart always --restart-delay 3
akbuzat autostart run
akbuzat autostart wait --timeout 60
akbuzat apps add redis --engine docker --image redis:7-alpine --autostart --restart on-failure --start
akbuzat daemon start --no-autostart ~/.local/share/akbuzat
```

Методы JSON-RPC: `autostart.status`, `autostart.run`, `autostart.set`.
События жизненного цикла публикуются в темы `autostart.status`, `autostart.completed`
и `apps.lifecycle`.

## Проверки

После сборки запустите на Linux `tests/api/run` (Node.js 22.6+, curl,
Caddy, timeout), затем `tests/browser/run`. Обе проверки используют порт
8443 по очереди и отдельные временные каталоги с секретами.
