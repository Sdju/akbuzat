<h1>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/logos/logo.svg">
    <img src="docs/logos/logo-on-light.svg" width="356" alt="Аҡбуҙат (Akbuzat)">
  </picture>
</h1>

**Akbuzat** — менеджер локальных веб-приложений. Он работает в фоне на вашем
компьютере, даёт каждому приложению постоянный адрес в браузере и управляет
запуском и остановкой его сервера.

Например, для двух проектов можно настроить два экземпляра одной веб-IDE,
каждый со своей рабочей папкой и закладкой. Вы открываете нужную закладку,
а Akbuzat запускает IDE в папке проекта. Запоминать порты и каждый раз
вводить команду запуска не нужно.

## Возможности

- Запуск по первому запросу. Все вкладки одного экземпляра используют общий процесс.
- Автоматическая остановка после закрытия последней вкладки (требуется расширение Chromium).
- Постоянные адреса вида `https://myide.ak.localhost:8443` с поддержкой HTTPS и WebSocket через Caddy, произвольные домены, алиасы и wildcard.
- Поддержка процессов, статических сайтов/SPA и контейнеров (`docker`, `podman`, `compose`), автозагрузка и супервизия.
- Управление приложениями из терминала, веб-панели и официальных [SDK для TypeScript, Python и Rust](docs/sdk.md).
- Удержание процесса на время фоновых задач (`lifecycle.hold`) и предотвращение сна ОС (`power.*`).
- Системная интеграция через JSON-RPC 2.0: системный трей, уведомления, глобальные сочетания клавиш (включая режим удержания), открытие app-окон (`windows.open`), ярлыки меню рабочего стола (`desktop.*`), нативные диалоги (`dialogs.*`), действия оболочки (`shell.*`), повторный запуск и URL-схемы (`launch.*`).
- Хранение секретов приложений в системном хранилище (`secrets.*`), постоянные каталоги хранения (`storage.*`), сведения о системе и возможностях сессии (`system.*`), метрики ресурсов (`apps.metrics`) и динамический запрос прав (`permissions.request`).
- Вызовы сервисов и подписки на события через JSON-RPC 2.0 и WebSocket.
- Экспериментальный Hub для удалённого доступа с отдельными правами для каждого устройства.

## Установка через npm

Akbuzat можно установить глобально через npm без сборки из исходников —
подходящий нативный бинарник для вашей ОС и архитектуры подтянется
автоматически из `optionalDependencies` (`linux-x64`, `linux-arm64`,
`darwin-arm64`, `darwin-x64`, `win32-x64`), вместе со встроенной веб-панелью и
файлами расширения Chromium:

```bash
npm install -g @akbuzat/platform
akbuzat --version
```

Для работы прокси-сервера потребуется установленный **Caddy 2** в `PATH` (либо
путь к нему в переменной `CADDY_BIN`) и доступное системное хранилище секретов
(Secret Service в Linux, Keychain в macOS, Credential Manager в Windows).

## Требования (сборка из исходников)

Для сборки из исходников нужен Rust 1.84+ с Cargo. Для запуска демо
понадобятся Node.js 22+, Caddy 2 в `PATH` и свободный порт 8443 (TCP и UDP).
Демону нужно доступное системное хранилище секретов. Поддерживаются Secret
Service в Linux (KWallet, GNOME Keyring), Keychain в macOS и Credential Manager
в Windows. В Linux для сборки нужны pkg-config и заголовки libdbus-1.

Сквозной сценарий с Chromium проверен на Linux. Инструкции для macOS и Windows
и особенности каждой платформы приведены в [руководстве по запуску](docs/setup.md).

## Быстрый старт

Для первого запуска на Linux достаточно терминала. Выполните из корня репозитория
в Bash следующие команды.

```bash
cargo build --locked
export AKBUZAT_RUNTIME=$(mktemp -d /tmp/ak.XXXXXXXX)
export PATH="$PWD/target/debug:$PATH"
scripts/run "$AKBUZAT_RUNTIME" >"$AKBUZAT_RUNTIME/server.log" 2>&1 &
daemon=$!
```

Когда демон запустится, проверьте демоприложение в том же терминале.

```bash
akbuzat apps list
akbuzat apps start myide
akbuzat apps get myide
```

В списке появится `myide`, а команда `get` вернёт `"running": true`.
Если демон не отвечает, проверьте журнал `$AKBUZAT_RUNTIME/server.log`.

Чтобы остановить приложение и завершить работу демона, выполните

```bash
akbuzat apps stop myide
kill "$daemon"
```

Для проверки запуска из закладки и автоматической остановки следуйте
[инструкции для Chromium](docs/setup.md#запуск-вручную-на-linux).
Она использует отдельный профиль браузера и тестовый сертификат.

## Конфигурация

Каждая секция `[[apps]]` в [akbuzat.toml](akbuzat.toml) описывает один экземпляр
приложения. Например, так зарегистрирован демосервер из репозитория.

```toml
[[apps]]
id = "myide"
argv = ["node", "examples/demo-app/server.mjs", "{port}"]
cwd = "."
lifetime = "tabs"
grace_seconds = 5
permissions = ["lifecycle.hold", "services.echo.copy", "events.emit.demo.done"]
```

Демон подставляет свободный TCP-порт вместо `{port}`. Сервер должен работать
на переднем плане, слушать `127.0.0.1` и отвечать кодом 2xx на `GET /healthz`.

В режиме `tabs` отсчёт пяти секунд начинается, когда расширение сообщает
о закрытии последней вкладки. Без расширения используйте `manual` и останавливайте
приложение командой `akbuzat apps stop`. После изменения конфигурации
перезапустите демон или выполните `akbuzat apps reload`.

### Статические сайты и SPA

Для статических страниц и SPA-приложений не нужно запускать отдельный сервер:
укажите `runtime = "static"`, и Caddy будет отдавать файлы напрямую по HTTPS
(с `encode zstd gzip`, опциональным SPA-фоллбеком на `index.html` и листингом
каталогов):

```toml
[[apps]]
id = "myspa"
runtime = "static"
cwd = "/path/to/project"

[apps.static]
root = "dist"          # каталог со статикой (по умолчанию cwd)
spa = true             # перенаправлять несуществующие пути на /index.html
index = "index.html"   # индексный файл (по умолчанию "index.html")
browse = false         # листинг каталога (по умолчанию false)
```

То же самое можно добавить на лету без перезапуска демона:

```bash
akbuzat apps add myspa --engine static --root /path/to/project/dist --spa
```

Если у SPA указан `depends_on = ["backend"]`, открытие сайта в браузере
автоматически поднимет зависимый backend-сервис.

### Настройка доменов (опционально)

По умолчанию каждое приложение получает адрес `<id>.ak.localhost:8443`.
При необходимости домены можно настроить гибче — глобально в секции `[domains]`
и индивидуально для каждого `[[apps]]`:

```toml
[domains]
base = "ak.localhost"       # базовый суффикс (по умолчанию "ak.localhost")
port = 8443                 # общий HTTPS-порт Caddy (по умолчанию 8443)
api = "api.ak.localhost"    # домен API (по умолчанию "api.<base>")
ui = "ui.ak.localhost"      # домен веб-панели (по умолчанию "ui.<base>")
api_aliases = []            # дополнительные алиасы для API
ui_aliases = []             # дополнительные алиасы для веб-панели

[[apps]]
id = "myide"
argv = ["node", "examples/demo-app/server.mjs", "{port}"]
cwd = "."
lifetime = "tabs"
grace_seconds = 5
domain = "ide.localhost"                                # произвольный основной домен
aliases = ["code.ak.localhost", "*.preview.localhost"]  # алиасы (точные и wildcard)
wildcard = true                                         # также маршрутизировать *.ide.localhost
```

Все поля опциональны: если их не указывать, поведение полностью совпадает с
режимом по умолчанию (`<id>.ak.localhost:8443`). Для произвольных не-`.localhost`
доменов (например `*.local`) понадобится локальный резолвинг (`/etc/hosts` или
dnsmasq) и выдача прав расширению на соответствующий домен для режима `tabs`.

## Безопасность

Akbuzat рассчитан на доверенные локальные приложения. Они работают с правами
пользователя демона и могут читать его файлы. Ограничьте доступ к каталогу
`AKBUZAT_RUNTIME` и системному хранилищу секретов. В `client.json` хранится
адрес API. Для входа в панель используйте `akbuzat operator-token`.

`permissions` в TOML теперь только запрашивает права. **После обновления**
ранее настроенные права нужно подтвердить. В консоли откройте карточку
приложения, нажмите **Разрешения**, отметьте права и сохраните выбор.
В CLI можно подтвердить весь запрос или отдельные права.
Например, для демосервера выполните `akbuzat permissions list`, затем
`akbuzat permissions approve myide`. Проверьте параметры запуска и введите
ID приложения. Команда остановит текущий экземпляр. При следующем запуске
демон проверит подтверждение. Для отзыва выполните `akbuzat permissions revoke myide`.
См. [матрицу разрешений и ограничения защиты](docs/api.md#матрица-разрешений-приложений).

## Документация

- [Запуск на разных ОС, сертификаты и расширение Chromium](docs/setup.md)
- [Веб-панель оператора и удалённый клиент](apps/web/README.md)
- [API v1, CLI и протокол JSON-RPC](docs/api.md)
- [SDK-пакеты для TypeScript, Python и Rust](docs/sdk.md)
- [Удалённый доступ через Hub](docs/hub.md)
- [Проект архитектуры и план экспериментов](docs/design.md)

## Разработка

Код демона, CLI, Hub, SDK и общих библиотек находится в [crates/](crates/).
В [apps/](apps/) находятся веб-панель и расширение Chromium, в [sdk/](sdk/)
— пакеты TypeScript (`@akbuzat/sdk`) и Python (`akbuzat`), в [crates/akbuzat-sdk/](crates/akbuzat-sdk/)
— Rust-крейт `akbuzat-sdk`, в [examples/](examples/) — демоприложение и эхо-сервис.

Для локальной проверки Rust-кода выполните те же команды, что и в [CI](.github/workflows/ci.yml).

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo build --locked
cargo test --locked
```

Сквозные тесты на Linux запускайте по очереди при остановленном демоне.
Для них дополнительно нужны Python 3, curl и Chromium с поддержкой распакованных расширений.

```sh
tests/api/run
tests/hub/run
tests/browser/run
```
