# Карточки системных функций

[Оценки и этапы](README.md) · [Общая интеграция и проверки](integration.md)

Ниже показаны варианты будущих контрактов. В Akbuzat уже доступны трей, глобальные сочетания KDE, уведомления Linux и секреты приложений. Действующее удержание `lifecycle.hold` управляет временем жизни приложения.

## 1. Трей

Akbuzat реализует [StatusNotifierItem и dbusmenu](../../crates/akbuzat-daemon/src/tray/linux.rs), [Win32 Shell_NotifyIconW и меню](../../crates/akbuzat-daemon/src/tray/windows.rs), [AppKit NSStatusBar](../../crates/akbuzat-daemon/src/tray/macos.rs). [Иконки](../../crates/akbuzat-daemon/src/tray/icon.rs) и вложенные меню поддерживают динамические обновления. Статическое меню сохраняется при остановке, динамическое сбрасывается. Отключение через `AKBUZAT_NO_TRAY=1` или `[tray] enabled = false`.

В [резиденте Projector](../../../image-gen/projector/packages/core/modules/os/modules/linux/resident.ts) клик вызывает `invokeSelected()`, хоткей вызывает `invokeSelected(true)`. Сохранить различие. Открытие страницы, корректный выход и рестарт передавать контроллеру Projector. Прямой stop процесса может оборвать работу терминалов.

**Приёмка.** Пройти [пилот](integration.md). Проверить `tray.get/set/clear`, `api.tray.onAction`, тему `tray.action.<app_id>`, пункты enabled и checked, вложенные меню, иконку и сброс. При перезапуске не должно появляться второго значка.

## 2. Глобальные сочетания

Изучить реализации Projector для [KDE KGlobalAccel](../../../image-gen/projector/packages/core/modules/os/modules/linux/shortcut.ts), [Windows](../../../image-gen/projector/packages/core/modules/os/modules/windows/resident.ts) и [macOS](../../../image-gen/projector/packages/core/modules/os/modules/darwin/helper.swift). Начать с KDE. Отдельно исследовать GlobalShortcuts через desktop portal для других рабочих столов. Проверить поддержку реальной сессией GNOME, KDE, X11 и Wayland. Для Windows рассмотреть RegisterHotKey, для macOS переиспользовать процесс AppKit-помощника.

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

Динамический интерфейс — `api.shortcuts.register({ id, keys })`, снятие регистрации и `api.shortcuts.onAction(handler)`. Статические сочетания остаются активными для запуска приложения. Динамические связаны с запуском. Определить приоритет настроек пользователя и конфигурации приложения.

**Приёмка.** Проверить конфликт двух приложений, занятую системой комбинацию, изменение настройки, отказ пользователя, повторную регистрацию и освобождение. Один ввод вызывает одно действие, в том числе при холодном старте.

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

**Сначала открытие.** Предложить `akbuzat apps open projector --path /settings`, принудительную вкладку через `--browser` и `api.windows.open({ path, mode: "app" })`. Использовать настроенный адрес экземпляра и безопасное разрешение относительного пути. Проверить поиск браузера, `--app`, выбор профиля, размер и запасной запуск системного браузера. Отдельный профиль может не содержать расширение учёта вкладок.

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

`akbuzat desktop install projector` регистрирует стабильный вызов `akbuzat apps open projector`. Путь к проекту, текущий порт и argv сервера остаются в конфигурации демона. Предусмотреть `desktop uninstall`, обновление иконок, общую идентичность для уведомлений и трея. Определить, что делает ярлык при остановленном демоне.

**Приёмка.** Установить дважды без дублей, найти запись в меню ОС, открыть после смены порта и каталога, проверить пути с пробелами. Удалить только созданные Akbuzat артефакты.

## 7. Каталог приложений ОС

Источники Projector — [GIO](../../../image-gen/projector/packages/core/modules/os/modules/linux/catalog.ts), [меню Пуск](../../../image-gen/projector/packages/core/modules/os/modules/windows/catalog.ts), [каталоги .app](../../../image-gen/projector/packages/core/modules/os/modules/darwin/catalog.ts). Начать при наличии второго потребителя или явной необходимости разгрузить резидент Projector.

Предлагаются `api.desktop.list()` и `api.desktop.launch(id)`. Отделить каталог ОС от реестра `apps.list`. Возвращать ID, локализованное название и ссылку на иконку. Загружать иконки лениво. Запускать по зарегистрированному ID. Нечёткий поиск, история, ранжирование и избранное остаются у лаунчера.

**Приёмка.** Проверить скрытые записи, дубли, локализацию, отсутствующую иконку, обновление после установки и удаления, неизвестный ID и запрет запуска при праве только на чтение.

## 8. Диалоги

[Linux-адаптер](../../../image-gen/projector/packages/core/modules/os/modules/linux/directories.ts) перебирает zenity, yad и kdialog. Сравнить [Windows](../../../image-gen/projector/packages/core/modules/os/modules/windows/directories.ts) и [macOS](../../../image-gen/projector/packages/core/modules/os/modules/darwin/directories.ts). Для прототипа оценить Rust-библиотеку rfd и desktop portal.

Сначала `api.dialogs.pickDirectory({ title })` для выбора проекта, затем `openFiles({ multiple })`, сохранение и подтверждение. Различать отмену, ошибку и отсутствие графической сессии. Определить владельца окна и поведение при параллельных запросах. Возвращённый путь хоста может быть недоступен внутри контейнера.

**Приёмка.** Проверить подтверждение, отмену, пробелы и Unicode в пути, завершение приложения во время выбора и отсутствие неожиданного диалога при удалённом запросе через Hub.

## 9. Предотвращение сна

[Удержания Akbuzat](../api.md) уже имеют причину, TTL, продление и снятие. Рассмотреть `api.lifecycle.hold({ reason, ttl: 300, preventSleep: true })` для совмещённой операции или `api.power.inhibit({ reason, ttl: 300 })` с отдельным release. Выбрать один контракт после проверки сценария независимого удержания. Сохранить отдельное право на блокировку сна. Удержание включённого экрана оставить за пределами первой версии.

Варианты для исследования — logind Inhibit или portal, Windows Power Requests, macOS IOPMAssertion.

**Приёмка.** Проверить системное состояние при двух держателях, продлении, снятии одного удержания, истечении TTL, аварийном выходе приложения и демона. Обычный `lifecycle.hold` не должен менять режим сна. Согласовать поведение при отказе ОС в совмещённой операции.

## 10. Метрики управляемых приложений

Начать с [процессов](../../crates/akbuzat-daemon/src/runtime/process.rs) и [контейнеров](../../crates/akbuzat-daemon/src/runtime/container.rs) Akbuzat. Изучить sysinfo и статистику контейнерного runtime. Сравнить платформенную инспекцию Projector для [Linux](../../../image-gen/projector/packages/core/modules/os/modules/linux/processes.ts), [Windows](../../../image-gen/projector/packages/core/modules/os/modules/windows/processes.ts) и [macOS](../../../image-gen/projector/packages/core/modules/os/modules/darwin/processes.ts).

Предложение — `api.apps.metrics("projector")` с `cpuPercent`, `memoryBytes`, `processCount`. До фиксации контракта определить интервал выборки, нормировку по ядрам, вид памяти, учёт потомков и обозначение недоступных значений. Начать с собственной панели Akbuzat. Общесистемный список процессов, cwd и сигналы оставить вне первого этапа.

**Приёмка.** Сравнить показания с системным инструментом на известной нагрузке. Проверить завершение потомка, повторное использование PID, перезапуск, контейнер, статическое приложение и отсутствие данных на первой выборке.

## 11. PTY

Сохранить в Projector [создание терминалов](../../../image-gen/projector/packages/server/modules/terminal/terminal.ts), [состояние сессий](../../../image-gen/projector/packages/server/modules/terminal/session-state.ts) и [завершение дерева процессов](../../../image-gen/projector/packages/server/modules/terminal/terminate.ts). Для долгих задач пока использовать удержания приложения.

Повод вернуться к вопросу — необходимость переживать перезапуск самой IDE. Рассмотреть самостоятельный опциональный сервер сессий. В оценку входят PTY и ConPTY, ввод и вывод, resize, сигналы, буферизация, ограничение потока, восстановление подключения, авторизация, владение процессами и совместимость с SSH, Docker и агентами.

**Критерий будущего прототипа.** Сохранить интерактивную сессию при перезапуске Projector, восстановить вывод и размеры, исключить подключение другого приложения и корректно завершить всё дерево процессов на каждой ОС. До доказательства пользы оставить этот этап вне основной разработки.
