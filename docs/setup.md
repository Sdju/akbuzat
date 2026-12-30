# Запуск Akbuzat и настройка Chromium

## Установка через npm

Для установки предсобранного бинарника Akbuzat, веб-панели и расширения Chromium:

```sh
npm install -g @akbuzat/platform
```

Пакет `@akbuzat/platform` автоматически устанавливает соответствующий
платформенный пакет (`@akbuzat/platform-linux-x64`,
`@akbuzat/platform-linux-arm64`, `@akbuzat/platform-darwin-arm64`,
`@akbuzat/platform-darwin-x64`, `@akbuzat/platform-win32-x64`) через
`optionalDependencies`. Caddy 2 не включён в пакет и должен быть доступен в
`PATH` (или указан через `CADDY_BIN`).

Для локальной сборки и проверки npm-пакета на текущей платформе:

```sh
cargo build --release --locked -p akbuzat
node scripts/npm-stage.mjs --local --pack
```

Собранные архивы появятся в `artifacts/npm/tarballs/`.

Сквозной запуск проверен в Linux с Chromium. Для Windows x64 GNU и macOS
ARM64 проверены типы и зависимости через cargo check и Clippy. Запуск на этих
ОС ещё предстоит проверить.

## Переносимость

Для сборки нужен Rust 1.84+, для тестов процессов — Node.js 22+ в PATH.
Из корня проекта выполните `cargo build --locked` и `cargo test --locked`.
Матрица [.github/workflows/ci.yml](../.github/workflows/ci.yml) выполняет сборку,
форматирование, Clippy и тесты на трёх ОС. Проверка Chromium запускается
отдельно на Linux.

| Функция | Linux и macOS | Windows |
| --- | --- | --- |
| HTTP приложения | TCP loopback либо Unix-сокет | TCP loopback |
| Служебные каналы | Unix-сокеты в каталоге 0700 | TCP loopback с секретом на запуск |
| Остановка приложения | SIGTERM группе, через 5 секунд SIGKILL | Принудительное завершение Job Object |
| Блокировка каталога | flock | Эксклюзивное открытие файла |

### Покрытие системных API по ОС

Актуальную доступность каждого адаптера в текущей сессии возвращает [`system.capabilities`](api.md#сведения-о-системе-и-возможности-сессии).

| Подсистема | Linux | macOS | Windows |
| --- | --- | --- | --- |
| Трей (`tray.*`) | StatusNotifierItem / dbusmenu | AppKit `NSStatusBar` | Win32 `Shell_NotifyIconW` |
| Секреты (`secrets.*`) | Secret Service | Keychain | Credential Manager |
| Каталоги хранения (`storage.*`) | XDG / `$HOME` | `~/Library` / `$HOME` | `LOCALAPPDATA` / `APPDATA` |
| Сведения и диагностика (`system.*`) | Есть | Есть | Есть |
| Запрос прав (`permissions.*`) | Есть | Есть | Есть |
| Открытие app-окон (`windows.open`, `apps.open`) | Chromium-браузеры + `xdg-open` | Chromium-браузеры + `open` | Chromium-браузеры + системный обработчик |
| Глобальные сочетания (`shortcuts.*`) | KDE KGlobalAccel, XDG Desktop Portal | Планируется | Планируется |
| Уведомления (`notifications.*`) | D-Bus `org.freedesktop.Notifications` | Планируется | Планируется |
| Ярлыки меню (`desktop.install` / `uninstall`) | XDG `.desktop` и иконки | Планируется | Планируется |
| Нативные диалоги (`dialogs.*`) | XDG Desktop Portal + `kdialog`/`zenity`/`yad` | Планируется | Планируется |
| Действия оболочки (`shell.*`) | `xdg-open`, `FileManager1`, XDG Trash | Планируется | Планируется |
| Предотвращение сна (`power.*`) | `systemd-logind`, XDG Desktop Portal | Планируется | Планируется |
| Повторный запуск и URL-схемы (`launch.*`) | Доставка событий + XDG `x-scheme-handler` | События без регистрации схем | События без регистрации схем |
| Метрики (`apps.metrics`) | `procfs` + `docker`/`podman`/`compose` | Контейнеры (`process` планируется) | Контейнеры (`process` планируется) |

Запускайте из корня проекта с Caddy в PATH. На macOS используйте короткий
приватный путь, например `target/debug/akbuzat serve "$(mktemp -d /tmp/ak.XXXXXXXX)"`.
На Windows можно начать с PowerShell.

```powershell
$runtime = Join-Path $env:LOCALAPPDATA "Akbuzat"
New-Item -ItemType Directory -Force $runtime | Out-Null
.\target\debug\akbuzat.exe serve $runtime
```

Проверьте, что каталог доступен только вашему пользователю. На Windows
демон не проверяет ACL. Caddyfile и tabs.token содержат служебный секрет.
TCP-порт приложения доступен локальным процессам напрямую. Приложение
должно само ограничивать доступ и слушать только 127.0.0.1. Между освобождением
порта и его захватом приложением возможна гонка. На Windows процесс включается
в Job Object сразу после запуска, поэтому потомки, созданные в этом промежутке,
могут остаться вне группы.

Для ручной настройки Native Messaging загрузите каталог `apps/extension` как
распакованное расширение и возьмите ID из chrome://extensions. Выполните
`python scripts/native-host.py RUNTIME USER_DATA_DIR --extension-id ID`.
USER_DATA_DIR — каталог данных браузера, содержащий Default. На Windows
скрипт копирует отладочный exe в RUNTIME и выводит путь манифеста. Регистрацию
в реестре выполняют отдельно по [инструкции для браузера](https://developer.chrome.com/docs/extensions/develop/concepts/native-messaging).
После пересборки обновите копию, закрыв браузер. Для установки доверия к
локальному CA Caddy в системное хранилище и NSS-базу браузеров выполните
`akbuzat trust <постоянный_каталог>` (для удаления — `akbuzat untrust <каталог>`).
Используйте для этого постоянный runtime-каталог (не одноразовый `/tmp/...`).
На Linux для доверия в Chromium и Firefox требуется утилита `certutil` из пакета
`nss` / `libnss3-tools`. Без расширения для проверки запуска можно использовать
режим manual.

## Проверка за один запуск на Linux

Нужны Rust с Cargo, Caddy 2 (в PATH или в `target/usr/bin/caddy`),
Chromium с поддержкой unpacked extensions, Node.js 22+, Python 3 и curl.
При активном TUN нужен прямой маршрут для loopback и исключение
`*.ak.localhost` из Fake-IP. Порт TCP/UDP 8443 должен быть свободен.

```sh
cargo build --locked
cargo test --locked
tests/browser/run
```

Тест запускает демон и отдельный профиль Chromium, проверяет отказ холодного
старта без навигации, две вкладки с общим PID, возврат до истечения отсрочки
и новый PID после остановки. По завершении демон останавливается.
В напечатанном каталоге под /tmp остаются журнал server.log, временный профиль
и ключи тестового CA. Не используйте этот CA для системного доверия.
curl проверяет цепочку с локальным корнем, Chromium получает исключение для
ключа конкретного тестового сертификата на время запуска.

## Запуск вручную на Linux

```sh
runtime=$(mktemp -d /tmp/ak.XXXXXXXX)
echo "$runtime"
scripts/run "$runtime"
```

В другом терминале подставьте выведенный путь в переменную runtime.
Для тестового профиля можно запустить браузер следующим образом.

```sh
python3 scripts/native-host.py "$runtime" "$runtime/chromium"
cert="$runtime/caddy/certificates/local/wildcard_.ak.localhost/wildcard_.ak.localhost.crt"
pin=$(openssl x509 -in "$cert" -pubkey -noout | openssl pkey -pubin -outform DER | openssl dgst -sha256 -binary | openssl base64 -A)
XDG_CONFIG_HOME="$runtime" chromium --user-data-dir="$runtime/chromium" \
  --load-extension="$PWD/apps/extension" --ignore-certificate-errors-spki-list="$pin" \
  about:blank https://myide.ak.localhost:8443/
```

Оставьте пустую вкладку открытой при закрытии демо. При полном выходе из
браузера последний снимок может не прийти. Если расширение не подтвердило
открытие и закрытие, приложение останется активным до остановки демона (Ctrl+C).

## Настройка процесса

В текущем формате [akbuzat.toml](../akbuzat.toml) каждая запись `[[apps]]`
регистрирует один экземпляр. Изменения применяются при перезапуске.
Процесс должен работать на переднем плане и отвечать 2xx на GET /healthz.
По умолчанию демон подставляет в аргументы `{port}` для TCP. Для Unix
укажите `transport = "unix"` и аргумент `{socket}`. Старые записи с
`{socket}` распознаются автоматически. В одной записи допустим только
один тип адреса. Рабочая директория задаётся
относительно корня репозитория. Режим `tabs` использует снимки расширения,
`manual` оставляет процесс до остановки демона. Демо использует 5 секунд
отсрочки. На Unix после SIGTERM демон ждёт до 5 секунд и при необходимости отправляет
SIGKILL группе процесса.

### Автозагрузка при старте Akbuzat

Чтобы нужные контейнеры и фоновые сервисы поднимались автоматически при запуске
`akbuzat serve` / `akbuzat daemon start` (без настройки системных демонов ОС),
добавьте `autostart = true` и при необходимости `restart = "on-failure"` (или `"always"`)
в нужные секции `[[apps]]` в `akbuzat.toml` либо включите их через CLI:

```sh
akbuzat autostart enable <id> --restart on-failure
akbuzat autostart status
```

Порядок запуска строится по графу `depends_on` (с дополнительным приоритетом
`autostart_order` и паузой `autostart_delay_seconds`), а при завершении Akbuzat сервисы
останавливаются в обратном порядке. Для запуска в безопасном режиме без автозагрузки
используйте флаг `--no-autostart` или переменную окружения `AKBUZAT_NO_AUTOSTART=1`.

### Произвольные домены, алиасы и wildcard

Для каждого `[[apps]]` опционально доступны поля:

- `domain` — произвольный основной домен (точный, например `"ide.localhost"`, или wildcard `"*.tenants.localhost"`). По умолчанию `<id>.<domains.base>`.
- `aliases` — список дополнительных доменов (точные и wildcard-шаблоны `*.<суффикс>`).
- `wildcard = true` — сокращение, добавляющее `*.<domain>` к точному основному домену.

Глобальная секция `[domains]` позволяет переопределить `base` (по умолчанию
`ak.localhost`), `port` (по умолчанию `8443`), `api`, `ui`, а также
`api_aliases` и `ui_aliases`. Для каждого пользовательского домена и wildcard
Caddy автоматически выпускает локальный сертификат через внутренний CA.
Приложению передаются переменные окружения `AKBUZAT_APP_DOMAINS` и (при наличии
точного основного домена) `AKBUZAT_APP_URL`.
