# `akbuzat-sdk` (Rust Crate)

Официальный асинхронный Rust SDK (Tokio) для интеграции локальных веб-приложений, сервисов и операторских утилит с [Akbuzat](../../README.md).

- **Полное покрытие API v1**: все 33 метода JSON-RPC 2.0 со строгими типами и переиспользованием типов `akbuzat-core` (`TraySpec`, `TrayAction`, `TrayIcon`, `TrayMenuItem`).
- **Автоопределение окружения**: `AkbuzatClient::from_env()`, `AkbuzatClient::try_from_env()` (для гибридного/автономного запуска) и `AkbuzatClient::from_runtime_dir(...)`.
- **Умные удержания (`Lease`)**: автоматическое продление каждые `ttl / 3`, `with_hold(...)`, `lost_watcher()`, безопасный `Drop`.
- **Потоковые события**: `EventSubscription<T>` поверх `tokio-tungstenite`.
- **Помощники для сервисов**: `ServiceRouter` для HTTP (Axum/Actix/Hyper) и STDIO-сервисов с constant-time проверкой `AKBUZAT_SERVICE_TOKEN`.

## Подключение

В `Cargo.toml` проекта:

```toml
[dependencies]
akbuzat-sdk = { path = "/path/to/akbuzat/crates/akbuzat-sdk" }
```

## Быстрый старт

```rust,no_run
use akbuzat_sdk::{AkbuzatClient, TrayAction, TrayMenuItem, TraySpec};
use serde_json::json;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Возвращает Ok(None), если приложение запущено вне Akbuzat
    let Some(ak) = AkbuzatClient::try_from_env()? else {
        return Ok(());
    };

    // Настройка системного трея
    ak.tray_set(
        &TraySpec {
            title: Some("My Rust App".into()),
            tooltip: Some("Готово к работе".into()),
            items: vec![
                TrayMenuItem::Item {
                    id: "open".into(),
                    label: "Открыть".into(),
                    enabled: true,
                    checked: None,
                    action: Some(TrayAction::OpenUrl { path: Some("/".into()) }),
                    items: vec![],
                },
                TrayMenuItem::Separator { separator: true },
                TrayMenuItem::Item {
                    id: "stop".into(),
                    label: "Остановить".into(),
                    enabled: true,
                    checked: None,
                    action: Some(TrayAction::AppStop),
                    items: vec![],
                },
            ],
            ..Default::default()
        },
        None,
    )
    .await?;

    // Удержание процесса на время фоновой задачи
    ak.with_hold("Background indexing", 60, None, async {
        // ... долгая работа ...
    })
    .await?;

    // Вызов другого сервиса и отправка события
    let _echo: serde_json::Value = ak
        .services_call("echo.copy", json!({ "hello": "world" }), None)
        .await?;
    ak.events_emit("demo.done", json!({ "ok": true })).await?;

    Ok(())
}
```

## HTTP и STDIO сервисы

```rust,no_run
use akbuzat_sdk::ServiceRouter;
use serde_json::json;

async fn example() -> akbuzat_sdk::SdkResult<()> {
    let router = ServiceRouter::new().method("copy", |params| async move {
        Ok(json!({ "copied": params }))
    });

    // Для STDIO-сервиса:
    router.run_stdio().await?;

    // Для HTTP-сервиса (например, внутри обработчика Axum):
    // let resp = router.handle_http("POST", auth_header, &body_bytes).await;
    Ok(())
}
```
