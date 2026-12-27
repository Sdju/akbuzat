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

После готовности демона CLI читает URL и токен оператора из системного
хранилища секретов по каноническому пути runtime. В `client.json` остаются
только URL и признак `keyring`. CLI сверяет URL перед отправкой токена.
Для входа в панель выполните `akbuzat operator-token`. Вывод команды секретен.
При недоступности хранилища демон не запускается, в том числе на headless-сервере.
Для остановки демона выполните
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

### Матрица разрешений приложений

В секции `[[apps]]` укажите, что **это приложение** может делать через локальный
API. Например, панель управления может видеть все приложения, запускать и
останавливать только `worker` и читать только его журнал.

```toml
[[apps]]
id = "dashboard"
argv = ["node", "dashboard.mjs", "{port}"]
permissions = [
  "apps.list", "apps.get.*",
  "apps.start.worker", "apps.stop.worker", "apps.logs.worker",
]
```

Без разрешений доступны `api.methods`, `api.schema`, `api.describe`, `self.get`,
`apps.get` для себя, список доступных методов `services.list` и отмена собственных
операций `services.cancel`. Права складываются. В строках с `<id>` можно указать
один ID или `*` для всех текущих и будущих ID. Например, `apps.logs.*` даёт
чтение всех журналов. Общих масок `*` и `apps.*` нет. Имена методов сервисов
и темы событий сравниваются целиком.

| Разрешение | Что получает приложение |
| --- | --- |
| `apps.list` | Список всех ID |
| `apps.get.<id>` | Полный статус, включая пути, домены, зависимости и удержания |
| `apps.start.<id>` | Запуск с зависимостями |
| `apps.stop.<id>` | Остановка даже при активных удержаниях |
| `apps.logs.<id>` | Журнал, в котором могут быть секреты |
| `apps.remove.<id>` | Удаление из реестра и по умолчанию из файла конфигурации |
| `autostart.status` | Состояние автозапуска всех приложений |
| `autostart.run` | Запуск всей очереди, включая зависимости |
| `autostart.set.<id>` | Настройки автозапуска и перезапуска с возможностью записи в файл |
| `config.reload` | Применение всего файла конфигурации, включая изменения прав и остановку изменённых приложений |
| `lifecycle.hold` | Список удержаний своего приложения, создание, продление и снятие собственных удержаний |
| `lifecycle.list.<id>` | Только чтение удержаний |
| `notifications.show` | Показ, замена и закрытие уведомлений текущего запуска приложения |
| `shortcuts.manage` | Регистрация сочетаний и получение событий своего приложения |
| `tray.manage` | Чтение, изменение и сброс своего меню, подписка на свои действия |
| `tray.list` / `tray.get.<id>` | Обзор трея / чтение меню одного приложения |
| `services.<сервис>.<метод>` | Вызов метода, включая запуск HTTP-поставщика при необходимости |
| `events.emit.<тема>` | Публикация от имени приложения |
| `events.subscribe.<тема>` | Подписка и отписка по WebSocket |
| `hub.config` | URL Hub и признак наличия токена |
| `clients.list` | Список клиентов, их прав и статусов |
| `clients.qr.<id>` / `clients.revoke.<id>` | Получение QR приглашения / отзыв доступа клиента |
| `admin` | Администрирование приложений и Hub, включая `apps.add`, `clients.pair`, управление чужими меню и удержаниями |

Права запуска и остановки независимы. Без права чтения статуса чужого приложения
ответ на запуск или остановку содержит только `id` и `running`.

**Полный доступ** выдавайте только доверенному администратору через
`permissions = ["admin"]`. Он сможет зарегистрировать произвольную команду,
запустить её от пользователя демона и выдать доступ другим. Поэтому добавление
приложений и привязка клиентов требуют `admin`. Приложение сохраняет собственный
токен запуска и ID в `self.get` и событиях. Правила [клиентов Hub](hub.md)
остаются отдельными. Метод `proxy.session.create` доступен только через Hub.

#### Подтверждение и отзыв

В веб-консоли откройте **Приложения → Разрешения** на карточке приложения.
Проверьте параметры запуска, отметьте нужные права и нажмите **Сохранить выбор**.
Для запроса `apps.start.*` можно отметить отдельные приложения или все текущие
и будущие. Чтобы отозвать часть прав, снимите соответствующие флажки и сохраните
выбор. Кнопка **Отозвать все** снимает все подтверждения. Для выдачи `admin`
потребуется ввести ID приложения. Изменение прав останавливает текущий экземпляр.
Новые права применятся при следующем запуске.

Для CLI задайте `AKBUZAT_RUNTIME`. При работающем демоне CLI и веб-консоль
используют одну конфигурацию из памяти. После изменения TOML сначала выполните
`akbuzat call config.reload` или перезагрузите конфигурацию из панели.
При остановленном демоне CLI работает из его каталога с `akbuzat.toml`.

```sh
akbuzat permissions list
# Подтвердить только указанные права из запроса
akbuzat permissions approve dashboard apps.list apps.get.worker
akbuzat apps start dashboard
akbuzat permissions revoke dashboard apps.get.worker
akbuzat permissions revoke dashboard
```

Без списка прав `approve` подтверждает весь запрос, `revoke` отзывает всё.
Внутри работающего приложения проверяйте права командой `akbuzat self get`.

#### RPC управления разрешениями

Доступ есть только у локального оператора. Приложения с `admin` и удалённые
клиенты Hub не могут менять или просматривать подтверждения через эти методы.

| Метод | Параметры и результат |
| --- | --- |
| `permissions.list` | Возвращает массив записей с ID, параметрами запуска, `requested`, `approved`, `effective`, `launchChanged`, `changedFields` и `revision`. У удалённых приложений `launch` равен `null`. |
| `permissions.grant` | Заменяет подтверждение для `id` непустым массивом `permissions`. Для `admin` передайте ID также в `confirmAdmin`. |
| `permissions.revoke` | Отзывает у `id` права из массива `permissions`. Без массива отзывает всё. |

При записи передайте `revision` из просмотренной записи. Ошибка `-32015` означает,
что параметры запуска, запрос или подтверждение изменились. Получите список
заново и повторно проверьте выбор. В параметрах запуска видны имена переменных
окружения. Аргументы команд могут содержать секреты. Для старых подтверждений
список изменённых полей доступен только после повторной выдачи прав.

В `$AKBUZAT_RUNTIME/grants.json` сохраняются подтверждения с HMAC-SHA256.
Ключ хранится отдельно в системном хранилище и меняется при каждой записи.
После отзыва последнего подтверждения ключ удаляется. Ручная правка файла,
отсутствие ключа или восстановление старой копии после отзыва оставят приложения
без дополнительных прав при новом запуске. Если файл повреждён, остановите
демон, отложите повреждённый файл и заново подтвердите права.

Демон выдаёт только пересечение запрошенных и одобренных прав. Удаление права
из TOML временно исключает его из выдачи. Для постоянного отзыва используйте
`revoke` или подтвердите сокращённый список заново. Изменение ID, каталога
запуска, команды, окружения, транспорта, доменов или параметров контейнера
требует нового подтверждения. Содержимое исполняемых файлов, скриптов и
образов не проверяется. Удаляя приложение, отзовите его подтверждение.
Отзыв `admin` сохраняет ранее созданные приложения и привязки клиентов.

**Граница защиты.** Подмена TOML сама по себе не даёт новых прав. Процесс
того же пользователя с доступом к разблокированному хранилищу может получить
секреты оператора. Ввод ID в терминале защищает от случайного подтверждения.
Для недоверенного кода нужна отдельная учётная запись или изоляция без доступа
к хранилищу, пользовательской шине D-Bus и файлам доверенных программ.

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

## Системные уведомления

Сервер приложения может сообщить о завершении фоновой задачи даже после закрытия вкладки. Сервер должен продолжать работу. При `lifetime = "tabs"` удерживайте запуск через `lifecycle.hold` на время задачи. В Linux демон обращается к `org.freedesktop.Notifications` в своей пользовательской сессии.

Добавьте `notifications.show` в `permissions` приложения и подтвердите право через [управление разрешениями](#подтверждение-и-отзыв). Методы доступны с токеном запущенного приложения. Оператор и удалённые клиенты Hub не могут выступать отправителем. Поле `app` передавать нельзя.

```ts
import { createClient } from '@akbuzat/sdk'

const api = createClient()
await api.notifications.show({
  id: 'job-42',
  title: 'Задача завершена',
  body: 'Изменено 12 файлов',
  action: { type: 'open_url', path: '/jobs/42' },
})
```

Из окружения того же приложения можно вызвать CLI.

```sh
akbuzat notifications show job-42 'Задача завершена' --body 'Изменено 12 файлов' --path /jobs/42
akbuzat notifications close job-42
```

- `notifications.show` принимает `id` (до 128 байт), `title` (до 128 символов), необязательные `body` (до 2048 символов обычного текста) и `action`. Повторный ID заменяет активное уведомление. Ответ `true` означает, что служба приняла сообщение. Режим «Не беспокоить» и настройки рабочего стола могут скрыть его.
- Действие `open_url` открывает путь на основном HTTPS-домене приложения в системном браузере. Путь до 1024 байт должен начинаться с одного `/`. Нужны основной домен и поддержка действий службой уведомлений.
- `notifications.close` принимает только `id` и возвращает `true` при закрытии или `false`, если такого активного ID нет. Одинаковые ID разных приложений независимы. При сбросе сессии демон запрашивает закрытие оставшихся уведомлений.
- Ошибка `-32015` означает недоступность службы, отключение через `AKBUZAT_NO_NOTIFICATIONS=1` у демона или неподдерживаемую ОС. Ошибка `-32016` означает достижение лимита в 32 активных уведомления или заполнение очереди приложения.

Выбор канала остаётся за приложением. Учитывайте настройку пользователя и отправляйте каждое событие через один канал, чтобы браузер и рабочий стол не показывали его дважды.

## Глобальные сочетания

На Linux с KDE Akbuzat регистрирует сочетания через KGlobalAccel. Они работают
при закрытой вкладке. Для отключения задайте демону `AKBUZAT_NO_SHORTCUTS=1`.
На остальных платформах регистрации получают статус `unavailable`.

Для вызова палитры добавьте в запись приложения в `akbuzat.toml` следующие поля
и подтвердите право `shortcuts.manage` через `permissions`.

```toml
permissions = ["shortcuts.manage"]

[[apps.shortcuts]]
id = "palette"
keys = "Ctrl+Alt+Space"
action = { type = "event", id = "palette.toggle" }

[[apps.shortcuts]]
id = "open"
keys = "Ctrl+Alt+P"
action = { type = "open_url", path = "/" }
```

Статические сочетания остаются после остановки процесса. Действия `open_url`,
`app_start`, `app_stop`, `app_restart` выполняет сам демон по настройке оператора.
Для `event` требуется подтверждённое право. Демон запускает приложение
с зависимостями и ждёт подписку на `shortcuts.action.<app_id>`. До 32 событий
хранятся в памяти текущего запуска до 30 секунд с момента нажатия. Событие
получает одно WebSocket-соединение приложения. При обрыве во время отправки
повторной доставки и подтверждения обработки нет. Источник — `@shortcuts`.

В серверном коде приложения можно добавить сочетание на время запуска.
В этом случае ID сочетания совпадает с ID события.

```ts
import { createClient } from '@akbuzat/sdk'

const api = createClient()
const subscription = await api.shortcuts.onAction(({ id }) => {
  if (id === 'palette.toggle') togglePalette()
  if (id === 'search') openSearch()
})
await api.shortcuts.register({ id: 'search', keys: 'Super+Shift+F' })
console.log(await api.shortcuts.list())
// При отключении функции
await api.shortcuts.unregister('search')
subscription.close()
```

RPC `shortcuts.register` принимает `id` и `keys`, возвращает `true` при принятии
запроса. Повторный вызов меняет сочетание. `shortcuts.unregister` принимает `id`
и возвращает признак удаления. Оба метода доступны только самому приложению
с правом `shortcuts.manage`. Статические записи можно изменить через конфигурацию.
При остановке или отзыве права динамические регистрации удаляются.

`shortcuts.list` без параметров возвращает массив записей с полями `app`, `id`,
`keys`, `dynamic`, `status`. Оператор видит все записи, приложение — свои.
Проверяйте статус после асинхронной регистрации. Возможны `pending`, `active`,
`denied` (нет разрешения), `conflict` (занято), `rejected` (KDE отклонил
назначение), `unavailable` (нет доступа к KGlobalAccel).

```sh
akbuzat shortcuts list
# Из окружения приложения с AKBUZAT_API и AKBUZAT_TOKEN
akbuzat shortcuts register search 'Super+Shift+F'
akbuzat shortcuts unregister search
```

На приложение допускается до 32 сочетаний. Используйте хотя бы один из
`Ctrl`, `Alt`, `Super`, при необходимости `Shift`, затем латинскую букву,
цифру, `Space` или `F1`–`F24`. При регистрации TOML имеет приоритет над
динамическими настройками и сохранёнными назначениями компонента в KDE.
При равном приоритете порядок определяется по ID приложения и сочетания.
Занятые другими компонентами клавиши не переназначаются. Демон повторяет
проверку таких сочетаний каждые 15 секунд.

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
