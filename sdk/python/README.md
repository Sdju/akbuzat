# `akbuzat` (Python SDK)

Официальный Python SDK (Python 3.10+) для интеграции веб-приложений (FastAPI, Flask, Django, Starlette, aiohttp), сервисов и скриптов с [Akbuzat](../../README.md).

- **Ноль внешних зависимостей** — работает полностью на стандартной библиотеке Python (включая собственный RFC 6455 WebSocket-клиент).
- **Два режима**: синхронный `AkbuzatClient` и асинхронный `AsyncAkbuzatClient`.
- **Полное покрытие API v1** (все 33 метода JSON-RPC 2.0).
- **Умные удержания**: `with client.lifecycle.hold(...)` и `async with await client.lifecycle.hold(...)` с автоматическим продлением каждые `ttl / 3`.
- **Помощники для сервисов**: `ServiceRouter` с готовыми адаптерами `asgi_app()` (FastAPI/Starlette), `wsgi_app()` (Flask/Django) и `run_stdio_service()` с constant-time проверкой `AKBUZAT_SERVICE_TOKEN`.

## Установка

Локально из репозитория:

```bash
pip install ./sdk/python
# или в режиме разработки:
pip install -e ./sdk/python
```

## Быстрый старт (синхронный)

```python
from akbuzat import (
    connect_optional,
    tray_action_app_stop,
    tray_action_open_url,
    tray_item,
    tray_separator,
)

ak = connect_optional()
if ak:
    ak.tray.set(
        title="My Python App",
        tooltip="Готово к работе",
        items=[
            tray_item("open", "Открыть", action=tray_action_open_url("/")),
            tray_separator(),
            tray_item("stop", "Остановить", action=tray_action_app_stop()),
        ],
    )

    with ak.lifecycle.hold("Model inference", ttl=60) as lease:
        run_heavy_job()
```

## Интеграция с FastAPI / Starlette (ASGI)

```python
from fastapi import FastAPI
from akbuzat import AsyncAkbuzatClient, ServiceRouter, connect_optional_async

app = FastAPI()
ak = connect_optional_async()
rpc = ServiceRouter()

@rpc.method("ping")
async def ping(params: dict):
    return {"pong": True, "echo": params}

@app.get("/healthz")
async def healthz():
    return {"ok": True}

# Автоматическая constant-time проверка Authorization: Bearer <AKBUZAT_SERVICE_TOKEN>
app.mount("/rpc", rpc.asgi_app())
```

## Подписки на события (sync и async)

```python
# Async:
async with AsyncAkbuzatClient.from_env() as ak:
    async with await ak.events.subscribe("demo.done") as sub:
        async for event in sub:
            print(event["source"], event["data"])

# Sync:
with AkbuzatClient.from_env() as ak:
    with ak.events.subscribe("demo.done") as sub:
        for event in sub:
            print(event["source"], event["data"])
```

## STDIO-сервис

```python
from akbuzat import run_stdio_service

if __name__ == "__main__":
    run_stdio_service({"copy": lambda params: params})
```

## Режим оператора

```python
from akbuzat import AkbuzatClient

with AkbuzatClient.from_runtime_dir("/path/to/runtime") as op:
    print(op.apps.list())
    op.apps.add({"id": "docs", "runtime": "static", "cwd": "/path/to/docs", "static": {"spa": True}})
```
