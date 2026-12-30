# Оставшиеся системные функции и платформенные адаптеры

[План](README.md) · [Сравнение со Skathi](skathi.md) · [Интеграция и проверки](integration.md)

Реализованные контракты (`tray`, `secrets`, `storage`, `system`, `permissions`, `windows.open`, а также Linux-реализации `shortcuts`, `notifications`, `desktop`, `dialogs`, `power`, `apps.metrics`, `shell`, `launch`) описаны в [docs/api.md](../api.md), [docs/sdk.md](../sdk.md) и [матрице ОС](../setup.md#покрытие-системных-api-по-ос). Ниже собрано только то, что ещё предстоит реализовать.

## 1. Платформенные адаптеры Windows и macOS

Для следующих API уже готовы контракты, RPC, CLI, все три SDK и Linux-бэкенды; остаются нативные адаптеры Windows и macOS (и ручная проверка в реальных графических сессиях):

| Подсистема | Контракт | Что реализовать на Windows и macOS | Ориентиры Projector |
|---|---|---|---|
| Глобальные сочетания | [`shortcuts.*`](../api.md#глобальные-сочетания) | Windows — `RegisterHotKey` (проверить режим `hold`); macOS — переиспользовать AppKit-помощник | [Windows](../../../image-gen/projector/packages/core/modules/os/modules/windows/resident.ts), [macOS](../../../image-gen/projector/packages/core/modules/os/modules/darwin/helper.swift) |
| Системные уведомления | [`notifications.*`](../api.md#системные-уведомления) | Windows Toast, macOS `UserNotifications`; согласовать идентичность отправителя, разрешения и значок с установкой ярлыков | [Клиент](../../../image-gen/projector/packages/client/modules/agent-core/lib/notify.ts) |
| Установка в системное меню | [`desktop.*`](../api.md#установка-в-системное-меню) | Windows — `.lnk` в меню Пуск; macOS — `.app` launcher bundle | [Windows](../../../image-gen/projector/packages/core/modules/os/modules/windows/install-desktop.ts), [macOS](../../../image-gen/projector/packages/core/modules/os/modules/darwin/install-desktop.ts) |
| Нативные диалоги | [`dialogs.*`](../api.md#нативные-диалоги) | Windows — File Dialog API; macOS — `NSOpenPanel` / `NSSavePanel` | — |
| Предотвращение сна | [`power.*`](../api.md#предотвращение-сна-power) | Windows — `PowerCreateRequest`/`PowerSetRequest`; macOS — `IOPMAssertionCreateWithName` | — |
| Метрики процессов | [`apps.metrics`](../api.md#метрики-управляемых-приложений) | Адаптеры сбора CPU/RSS/дерева процессов для `runtime = "process"` на Windows и macOS (контейнеры уже работают кроссплатформенно) | — |
| Действия оболочки | [`shell.*`](../api.md#открытие-ссылок-и-файлов) | Открытие URL/путей, выделение в проводнике/Finder и системная корзина на Windows и macOS | — |
| URL-схемы | [`launch.*`](../api.md#повторный-запуск-и-url-схемы) | Регистрация и удаление обработчиков `registerProtocol`/`unregisterProtocol` в реестре Windows и Launch Services macOS с сохранением чужих обработчиков | — |

Отдельно остаётся ручная проверка уже реализованных `secrets.*` (Keychain, Credential Manager) и `tray.*` на реальных машинах Windows и macOS.

## 2. Управление окнами (этап 2)

Открытие app-окон (этап 1: `[apps.window]`, `windows.open`, `apps.open`, `open_window`) реализовано — см. [docs/api.md](../api.md#открытие-окон-приложений).

Для второго этапа (`focus`, `hide`, `close`, `toggle`) нужен устойчивый ID собственного окна. PID браузера может относиться к нескольким окнам разных приложений.

- Linux: сравнить `wmctrl`/`xdotool` из [адаптера Projector](../../../image-gen/projector/packages/core/modules/os/modules/linux/windows.ts), отдельно проверить ограничения Wayland.
- Windows: изучить HWND ([windows.ts](../../../image-gen/projector/packages/core/modules/os/modules/windows/windows.ts)).
- macOS: изучить `NSRunningApplication` ([windows.ts](../../../image-gen/projector/packages/core/modules/os/modules/darwin/windows.ts)).
- Исследовать существующее расширение Chromium (`apps/extension`) как источник ID окна.

**Приёмка.** Два приложения в одном профиле, отсутствие воздействия на чужое окно, корректная обработка потери ID и честный ответ при недоступном управлении фокусом.

## 3. Расширение глобальных сочетаний

На Linux реализованы KDE KGlobalAccel, XDG Desktop Portal, `mode = "hold"` и `shortcuts.capabilities` — см. [docs/api.md](../api.md#глобальные-сочетания). Вне текущего покрытия остаются:

- Однократный захват сочетания (`capture`) для настройки хоткея пользователем (с отменой и обработкой отказа ОС).
- Кнопки мыши (`mouse`) и скан-коды (`scancodes`) — сейчас честно возвращают `false` в `shortcuts.capabilities`.

**Приёмка в реальной графической сессии.** Проверить конфликт двух приложений, занятую системой комбинацию, изменение настройки, отказ пользователя, автоповтор, отпускание и потерю связи во время удержания на реальных сессиях KDE, GNOME, X11 и Wayland.

## 4. Расширение диалогов и файлов (`appFiles`)

Файловые диалоги (`pickDirectory`, `openFiles`, `saveFile`) реализованы на Linux — см. [docs/api.md](../api.md#нативные-диалоги). Остаются:

- Диалог подтверждения (`confirm`).
- Получение пути хоста из перетащенного в браузер `File` (см. [сравнение со Skathi](skathi.md)).

## 5. Каталог приложений ОС

Источники Projector — [GIO](../../../image-gen/projector/packages/core/modules/os/modules/linux/catalog.ts), [меню Пуск](../../../image-gen/projector/packages/core/modules/os/modules/windows/catalog.ts), [каталоги .app](../../../image-gen/projector/packages/core/modules/os/modules/darwin/catalog.ts). Начать при наличии второго потребителя или явной необходимости разгрузить резидент Projector.

Предлагаются `api.desktop.list()` и `api.desktop.launch(id)` с раздельными правами `desktop.list` и `desktop.launch`. Отделить каталог ОС от реестра `apps.list`. Возвращать ID, локализованное название и ссылку на иконку, загружать иконки лениво, запускать по зарегистрированному ID. Нечёткий поиск, история, ранжирование и избранное остаются у лаунчера.

**Приёмка.** Скрытые записи, дубли, локализация, отсутствующая иконка, обновление после установки и удаления, неизвестный ID и запрет запуска при праве только на чтение.

## 6. PTY

Сохранить в Projector [создание терминалов](../../../image-gen/projector/packages/server/modules/terminal/terminal.ts), [состояние сессий](../../../image-gen/projector/packages/server/modules/terminal/session-state.ts) и [завершение дерева процессов](../../../image-gen/projector/packages/server/modules/terminal/terminate.ts). Для долгих задач использовать `lifecycle.hold`.

Повод вернуться к вопросу — необходимость переживать перезапуск самой IDE. Рассмотреть самостоятельный опциональный сервер сессий. В оценку входят PTY и ConPTY, ввод и вывод, resize, сигналы, буферизация, ограничение потока, восстановление подключения, авторизация, владение процессами и совместимость с SSH, Docker и агентами.

**Критерий будущего прототипа.** Сохранить интерактивную сессию при перезапуске Projector, восстановить вывод и размеры, исключить подключение другого приложения и корректно завершить всё дерево процессов на каждой ОС. До доказательства пользы оставить этот этап вне основной разработки.

## 7. Захват источников (P2) и тактильная отдача (P3)

- **`appCapture` (P2):** пока использовать браузерный `getDisplayMedia()`. Нативный список окон/экранов с миниатюрами и передачу выбранного источника в браузер проектировать при появлении потребителя.
- **`appHaptics` (P3):** тактильную отдачу мыши, трекпада и пера отложить до появления приложения и устройства для проверки.
