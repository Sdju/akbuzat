# Карточки системных функций

[Сравнение со Skathi](skathi.md) · [Оценки и этапы](README.md) · [Общая интеграция и проверки](integration.md)

Ниже показаны варианты будущих контрактов. В Akbuzat уже доступны трей, глобальные сочетания KDE, уведомления и ярлыки Linux, секреты приложений. Действующее удержание `lifecycle.hold` управляет временем жизни приложения.

## 1. Трей

Akbuzat реализует [StatusNotifierItem и dbusmenu](../../crates/akbuzat-daemon/src/tray/linux.rs), [Win32 Shell_NotifyIconW и меню](../../crates/akbuzat-daemon/src/tray/windows.rs), [AppKit NSStatusBar](../../crates/akbuzat-daemon/src/tray/macos.rs). [Иконки](../../crates/akbuzat-daemon/src/tray/icon.rs) и вложенные меню поддерживают динамические обновления. Статическое меню сохраняется при остановке, динамическое сбрасывается. Отключение через `AKBUZAT_NO_TRAY=1` или `[tray] enabled = false`.

В [резиденте Projector](../../../image-gen/projector/packages/core/modules/os/modules/linux/resident.ts) клик вызывает `invokeSelected()`, хоткей вызывает `invokeSelected(true)`. Сохранить различие. Открытие страницы, корректный выход и рестарт передавать контроллеру Projector. Прямой stop процесса может оборвать работу терминалов.

**Приёмка.** Пройти [пилот](integration.md). Проверить `tray.get/set/clear`, `api.tray.onAction`, тему `tray.action.<app_id>`, пункты enabled и checked, вложенные меню, иконку и сброс. При перезапуске не должно появляться второго значка.

## 2. Глобальные сочетания

[Регистрация и доставка в KDE](../api.md#глобальные-сочетания) уже работают через KGlobalAccel. Сравнить реализации Projector для [KDE KGlobalAccel](../../../image-gen/projector/packages/core/modules/os/modules/linux/shortcut.ts), [Windows](../../../image-gen/projector/packages/core/modules/os/modules/windows/resident.ts) и [macOS](../../../image-gen/projector/packages/core/modules/os/modules/darwin/helper.swift). Отдельно исследовать GlobalShortcuts через desktop portal для других рабочих столов. Проверить поддержку реальной сессией GNOME, KDE, X11 и Wayland. Для Windows рассмотреть RegisterHotKey, для macOS переиспользовать процесс AppKit-помощника.

```toml
[[apps.shortcuts]]
id = "palette"
keys = "Ctrl+Alt+Space"
action = { type = "event", id = "palette.toggle" }

[[apps.shortcuts]]
id = "open"
keys = "Ctrl+Alt+P"
action = { type = "open_url", path = "/" }
```

Сейчас доступны `api.shortcuts.register({ id, keys })`, `unregister(id)`, `list()` и `onAction(handler)`. Динамические записи действуют до остановки или отзыва права. Статические записи имеют приоритет и могут запустить приложение.

**P1 (реализовано для Linux).** Добавлен режим удержания `mode = "hold"` с фазами `phase: "pressed" | "released"`, подавлением автоповтора клавиатуры и синтетическим событием `released` (`reason`: `"unregistered"`, `"reassigned"`, `"lost"`) при потере регистрации или обрыве бэкенда. На Linux поддержаны KDE KGlobalAccel (`globalShortcutPressed` + `globalShortcutReleased`) и XDG Desktop Portal (`org.freedesktop.portal.GlobalShortcuts` с `Activated` + `Deactivated`), расширен набор клавиш, добавлен метод диагностики `shortcuts.capabilities` с раздельной проверкой `register`, `hold`, `capture`, `mouse`, `scancodes`, обновлены CLI и все три SDK. Изолированные D-Bus-проверки обоих бэкендов и сценарии удержания выполняет [tests/api/shortcuts](../../tests/api/shortcuts). Однократный захват сочетания, кнопки мыши и скан-коды честно помечены как недоступные (`false`) для KDE/Portal; адаптеры Windows и macOS остаются отдельными задачами.

**Приёмка.** Проверить конфликт двух приложений, занятую системой комбинацию, изменение настройки, отказ пользователя, повторную регистрацию и освобождение. Один ввод вызывает одно действие, в том числе при холодном старте. Для диктовки проверить автоповтор, отпускание и потерю связи во время удержания.

## 3. Системные уведомления

В Akbuzat реализован [Linux API](../api.md#системные-уведомления) для показа, замены, закрытия и открытия пути по клику. Проверка HTTP, CLI, изоляции приложений и перехода по клику с подменой браузера — `tests/api/notifications`. Для проверки в текущей графической сессии — `cargo test -p akbuzat-daemon --lib notifications_desktop -- --ignored`. Остались интеграция с Projector и адаптеры Windows и macOS.

[Клиент Projector](../../../image-gen/projector/packages/client/modules/agent-core/lib/notify.ts) проверяет разрешение браузера и скрытое состояние страницы, ограничивает текст, назначает tag и обрабатывает переход по клику. Для работы без вкладки инициировать уведомления из серверных событий завершения, ошибки, вопроса и запроса разрешения. Сохранить выбор пользователя, исключить дубли с браузерным каналом.

```ts
await api.notifications.show({
  id: "agent-42",
  title: "Агент завершил работу",
  body: "Изменено 12 файлов",
  action: { type: "open_url", path: "/jobs/42" },
})
```

Путь иллюстративный. Фактическую ссылку формирует Projector. Кандидаты для прототипов — D-Bus `org.freedesktop.Notifications`, Windows Toast, macOS UserNotifications. Проверить требования к идентичности отправителя, разрешениям и значку вместе с установкой ярлыков.

**Приёмка.** Показать уведомление при закрытом браузере и работающем сервере. Проверить замену и закрытие по ID, независимость одинаковых ID разных приложений, переход в нужную задачу, отсутствие дублей и поведение при выключенных уведомлениях.

## 4. Секреты

Реализованы [методы управления секретами](../api.md#секреты-приложений), CLI и три SDK. Демон обращается к системному хранилищу через [akbuzat-credentials](../../crates/akbuzat-credentials/src/secrets.rs). Проверки с подменой хранилища выполняют модульные тесты и [tests/api/secrets](../../tests/api/secrets). Остаётся ручная проверка Secret Service, Keychain и Credential Manager.

**Отдельный перенос Projector.** Подключить адаптер `SecretBackend` в [Vault](../../../image-gen/projector/packages/server/modules/secrets/vault.ts). Приостановить запись на время переноса. Для каждого имени прочитать оригинал и проверить, что целевой ключ отсутствует или уже содержит то же значение. При конфликте сохранить обе записи. После записи повторно прочитать ключ через RPC в обход кеша Vault и сравнить с оригиналом. Удалять оригинал только после совпадения и повторной проверки, что он не изменился. При любой ошибке сохранить оригинал. Обновить кеш Vault и проверить повторный запуск. Не выводить значения в отчёт.

## 5. Открытие и управление окнами

[open.rs](../../crates/akbuzat-daemon/src/tray/open.rs) запускает системный браузер. Projector уже ищет Chromium, Chrome, Brave и Edge. Сравнить [Linux](../../../image-gen/projector/packages/core/modules/os/modules/linux/windows.ts), [Windows](../../../image-gen/projector/packages/core/modules/os/modules/windows/windows.ts) и [macOS](../../../image-gen/projector/packages/core/modules/os/modules/darwin/windows.ts).

```toml
[apps.window]
mode = "app"
browser = "auto"
width = 1280
height = 900
```

**Этап 1 (реализовано).** Реализованы секция `[apps.window]` (`mode`, `browser`, `width`, `height`, `profile`), расширение `apps.open` (`--path`, `--browser`, `--mode`, `--window-browser`, `--width`, `--height`, `--profile`), RPC `windows.open` с правом `windows.open`, действие `open_window` для трея, сочетаний и уведомлений, диагностика `windows` в `system.capabilities`, CLI (`akbuzat windows open`, `akbuzat apps open`) и три SDK. Поддержан поиск Chromium/Chrome/Brave/Edge/Vivaldi с `--app=<url>`, `--window-size`, `--profile-directory` / `--user-data-dir` (`isolated`), `--class=akbuzat-<id>` на Linux и автоматическим откатом к системному браузеру (`fallback: true`). Сквозную проверку с подставными `chromium` и `xdg-open` выполняет [tests/api/windows](../../tests/api/windows).

**Позже управление.** Для `focus/hide/close/toggle` нужен устойчивый ID собственного окна. Linux-адаптер Projector использует wmctrl и xdotool. Отдельно проверить ограничения Wayland. На Windows изучить HWND, на macOS — NSRunningApplication. Исследовать существующее расширение Chromium как источник ID окна. PID может относиться к нескольким окнам.

**Приёмка.** Открыть основной адрес и настройки при остановленном сервере, с работающим браузером и без установленного Chromium. Проверить повторный запуск и закрытие последнего окна при `tabs`. Для второго этапа проверить два приложения в одном профиле, отсутствие воздействия на чужое окно, потерю ID и честный ответ при недоступном управлении фокусом.

## 6. Установка в системное меню

[Реализовано для Linux/XDG](../api.md#установка-в-системное-меню). Локальный оператор устанавливает и удаляет ярлыки через CLI или RPC. `apps.open` открывает основной адрес в системном браузере. Проверка через GIO находится в `tests/api/desktop`. Для Windows и macOS остаются отдельные адаптеры установки.

Образцы Projector — [XDG](../../../image-gen/projector/packages/core/modules/os/modules/linux/install-desktop.ts), [меню Пуск](../../../image-gen/projector/packages/core/modules/os/modules/windows/install-desktop.ts), [macOS](../../../image-gen/projector/packages/core/modules/os/modules/darwin/install-desktop.ts). Предлагаются .desktop и XDG icons, .lnk и .app launcher bundle.

```toml
[apps.desktop]
enabled = true
icon = "./projector.png"
categories = ["Development"]
```

`akbuzat desktop install projector` регистрирует стабильный вызов `akbuzat apps open projector`. Путь к проекту, текущий порт и argv сервера остаются в конфигурации демона. Повторная установка обновляет значок, `desktop uninstall` удаляет ярлык. При остановленном демоне CLI сообщает об ошибке. Согласовать идентичность ярлыка, уведомлений и трея.

**Приёмка.** Установить дважды без дублей, найти запись в меню ОС, открыть после смены порта и каталога, проверить пути с пробелами. Удалить только созданные Akbuzat артефакты.

## 7. Каталог приложений ОС

Источники Projector — [GIO](../../../image-gen/projector/packages/core/modules/os/modules/linux/catalog.ts), [меню Пуск](../../../image-gen/projector/packages/core/modules/os/modules/windows/catalog.ts), [каталоги .app](../../../image-gen/projector/packages/core/modules/os/modules/darwin/catalog.ts). Начать при наличии второго потребителя или явной необходимости разгрузить резидент Projector.

Предлагаются `api.desktop.list()` и `api.desktop.launch(id)`. Отделить каталог ОС от реестра `apps.list`. Возвращать ID, локализованное название и ссылку на иконку. Загружать иконки лениво. Запускать по зарегистрированному ID. Нечёткий поиск, история, ранжирование и избранное остаются у лаунчера.

**Приёмка.** Проверить скрытые записи, дубли, локализацию, отсутствующую иконку, обновление после установки и удаления, неизвестный ID и запрет запуска при праве только на чтение.

## 8. Диалоги (P0)

**Реализовано для Linux.** Реализованы [нативные диалоги](../api.md#нативные-диалоги) (`dialogs.pickDirectory`, `dialogs.openFiles`, `dialogs.saveFile`), право `dialogs.open`, ограничение одного активного диалога на приложение (`-32023`), CLI (`akbuzat dialogs`), три SDK и отмена активного диалога при остановке приложения или отзыве права. На Linux используется XDG Desktop Portal (`org.freedesktop.portal.FileChooser`) с fallback на `kdialog`/`zenity`/`yad`. Сквозную проверку Portal D-Bus и CLI-fallback выполняет [tests/api/dialogs](../../tests/api/dialogs). Для Windows и macOS остаются отдельные платформенные адаптеры; диалоги подтверждения (`confirm`) и получение пути из перетащенного в браузер файла остаются отдельными задачами из [сравнения с appFiles](skathi.md).

**Приёмка.** Проверить подтверждение, отмену, пробелы и Unicode в пути, завершение приложения во время выбора и отсутствие неожиданного диалога при удалённом запросе через Hub.

## 9. Предотвращение сна

**Реализовано для Linux.** Реализованы оба контракта — [независимый API `power.*`](../api.md#предотвращение-сна-power) (`power.inhibit`, `power.renew`, `power.release`, `power.list`) и совмещённый `lifecycle.hold({ preventSleep: true })` поверх него — с отдельным правом `power.inhibit` (плюс `power.list.<id>`), диагностикой `power` в `system.capabilities`, CLI (`akbuzat power`, `akbuzat lifecycle hold --prevent-sleep`) и тремя SDK. Фоновый таймер демона снимает системную блокировку точно по истечении TTL, а также при освобождении последнего держателя, остановке/аварийном выходе приложения, отзыве права `power.inhibit` и завершении демона. При отказе ОС совмещённый `lifecycle.hold({ preventSleep: true })` завершается атомарно с `-32028` (`POWER_UNAVAILABLE`) без создания удержания; обычный `lifecycle.hold` не затрагивает режим сна. На Linux поддержаны `systemd-logind` (`org.freedesktop.login1.Manager.Inhibit`, работает и без графической сессии) с откатом к XDG Desktop Portal (`org.freedesktop.portal.Inhibit`). Изолированные D-Bus-проверки обоих бэкендов выполняет [tests/api/power](../../tests/api/power). Адаптеры Windows (`PowerCreateRequest`/`PowerSetRequest`) и macOS (`IOPMAssertionCreateWithName`) остаются отдельными задачами.

**Приёмка.** Проверить системное состояние при двух держателях, продлении, снятии одного удержания, истечении TTL, аварийном выходе приложения и демона. Обычный `lifecycle.hold` не должен менять режим сна. Согласовать поведение при отказе ОС в совмещённой операции.

## 10. Метрики управляемых приложений

**Реализовано для Linux.** Реализован метод [метрик управляемых приложений](../api.md#метрики-управляемых-приложений) `apps.metrics` (`cpuPercent`, `memoryBytes`, `processCount`, `available`, `source`, `sampledAtMs`, `intervalMs`, `reason`), право `apps.metrics.<id>` / `apps.metrics.*`, CLI (`akbuzat apps metrics <id>`), три SDK (Rust, TypeScript, Python) и отображение метрик в локальной панели `apps/web` (`AppCard.vue` + `PermissionsEditor.vue`). На Linux для `process` используется `/proc` с суммированием дерева потомков и процессной группы (исключая зомби), защитой от повторного использования PID по `(pid, starttime)`, суммарным RSS, шкалой CPU `100% = 1 ядро`, коротким кешем выборки и честным `cpuPercent: null` (`reason: "warming_up"`) на первой выборке и после перезапуска; для `docker`, `podman` и `compose` — `<engine> stats --no-stream --format json`. Сквозную проверку выполняет [tests/api/metrics](../../tests/api/metrics). Адаптеры Windows и macOS для `process`, а также общесистемный список процессов, `cwd` и сигналы остаются вне первого этапа.

**Приёмка.** Сравнить показания с системным инструментом на известной нагрузке. Проверить завершение потомка, повторное использование PID, перезапуск, контейнер, статическое приложение и отсутствие данных на первой выборке.

## 11. PTY

Сохранить в Projector [создание терминалов](../../../image-gen/projector/packages/server/modules/terminal/terminal.ts), [состояние сессий](../../../image-gen/projector/packages/server/modules/terminal/session-state.ts) и [завершение дерева процессов](../../../image-gen/projector/packages/server/modules/terminal/terminate.ts). Для долгих задач пока использовать удержания приложения.

Повод вернуться к вопросу — необходимость переживать перезапуск самой IDE. Рассмотреть самостоятельный опциональный сервер сессий. В оценку входят PTY и ConPTY, ввод и вывод, resize, сигналы, буферизация, ограничение потока, восстановление подключения, авторизация, владение процессами и совместимость с SSH, Docker и агентами.

**Критерий будущего прототипа.** Сохранить интерактивную сессию при перезапуске Projector, восстановить вывод и размеры, исключить подключение другого приложения и корректно завершить всё дерево процессов на каждой ОС. До доказательства пользы оставить этот этап вне основной разработки.

## 12. Открытие ссылок и файлов (P0)

**Реализовано для Linux.** Реализованы [действия оболочки](../api.md#открытие-ссылок-и-файлов) (`shell.openExternal`, `shell.openPath`, `shell.showItemInFolder`, `shell.trashItem`), раздельные права `shell.openExternal`, `shell.openPath`, `shell.showItemInFolder`, `shell.trashItem`, настройка `[apps.shell]` (`allowed_paths`, `allowed_schemes`), CLI (`akbuzat shell`) и три SDK. Пути проверяются через `canonicalize` относительно каталогов приложения (`storage.getAppFolder`), путей из `dialogs.*` текущей сессии и `[apps.shell].allowed_paths` с блокировкой исполняемых файлов для `openPath`. На Linux используются `xdg-open` без оболочки, D-Bus `org.freedesktop.FileManager1.ShowItems` (с fallback на `xdg-open`) и `gio trash` / XDG Trash. Сквозную проверку выполняет [tests/api/shell](../../tests/api/shell). Для Windows и macOS остаются отдельные платформенные адаптеры.

**Приёмка.** Проверить разрешённые каталоги, выход через символьную ссылку, запуск исполняемого файла, неизвестную схему и отсутствие обработчика. Проверить восстановление тестового файла из корзины. Если корзина недоступна, вернуть ошибку и сохранить файл.

## 13. Каталоги и сведения о системе (P0–P1)

**P0 (реализовано).** Реализованы [каталоги хранения](../api.md#каталоги-хранения) (`storage.info`, `storage.getUserFolder` с `downloads`, `documents`, `desktop`, `storage.getAppFolder` с `data`, `config`, `cache`, `logs`), права `storage.userFolders` и `storage.appFolders`, CLI (`akbuzat storage`) и три SDK. Постоянные каталоги привязаны к ID приложения в стандартных каталогах ОС и сохраняются при смене runtime; `storage.info` возвращает только разрешённые управляемые каталоги и признак `containerized`. Секреты хранятся через существующий API.

**P1 (реализовано).** Реализованы [сведения о системе и возможности сессии](../api.md#сведения-о-системе-и-возможности-сессии) (`system.info`, `system.capabilities`), CLI (`akbuzat system info`, `akbuzat system capabilities`) и три SDK. `system.info` сообщает ОС, архитектуру, нормализованные BCP 47 локали хоста и состояние графической сессии; `system.capabilities` проверяет все 9 системных подсистем и разделяет `osSupported`, `adapterAvailable`, `permitted` и итоговое `available`. Методы доступны локальному приложению и оператору и закрыты для удалённых клиентов Hub (для удалённого интерфейса выбор языка остаётся на стороне клиента). Сквозную проверку без графической сессии выполняет [tests/api/system](../../tests/api/system).

**Приёмка.** Сравнить пути двух приложений, проверить сохранность данных после смены runtime, отсутствие стандартного каталога и расхождение путей хоста и контейнера. Проверить ответ без графической сессии.

## 14. Запрос прав приложением (P0)

Реализованы [методы запроса и подписки на права](../api.md#запрос-прав-приложением) (`permissions.query`, `permissions.request`, `permissions.deny`, событие `permissions.changed.<app_id>`), CLI, три SDK и отображение динамических заявок в локальной панели `apps/web`. Приложение может запрашивать любые валидные права (кроме `admin`), обычные изменения применяются на лету с очисткой отозванных ресурсов и проверкой `revision`. Разрешения браузера на микрофон и камеру остаются отдельными.

**Приёмка.** Проверить отказ, повторный запрос, устаревшую ревизию, отзыв при активной подписке и запрет самостоятельной выдачи прав. После переподключения заново читать эффективные права.

## 15. Повторный запуск и URL-схемы (P1)

**Реализовано для Linux.** Реализованы [повторный запуск и URL-схемы](../api.md#повторный-запуск-и-url-схемы) (`launch.info`, `launch.isProtocolRegistered`, `launch.registerProtocol`, `launch.unregisterProtocol`, `launch.dispatch` и событие `launch.received.<app_id>` / `api.launch.onLaunch`), право `launch.receive`, настройка `[apps.launch]` (`protocols`, `open_browser`), CLI (`akbuzat launch`) и три SDK. При холодном старте первый запрос сохраняется в `launch.info().initial` и ставится в очередь `launch.received.<app_id>` с уникальным `id` и `coldStart: true` (очередь до 32 событий, TTL 30 с, доставка одному WS-соединению). На Linux используется XDG `x-scheme-handler/<scheme>` (скрытый `.desktop` с `X-Akbuzat-Owner` и `$XDG_CONFIG_HOME/mimeapps.list`) с проверкой конфликтов (`-32026`) и сохранением чужих обработчиков. Сквозную проверку выполняет [tests/api/launch](../../tests/api/launch). Для Windows и macOS остаются отдельные платформенные адаптеры регистрации схем.

**Приёмка.** Проверить холодный и повторный запуск, два быстрых открытия, занятое имя схемы, некорректный URL и недоступный файл. Внешние аргументы считать недоверенными. При удалении регистрации сохранить чужие обработчики.
