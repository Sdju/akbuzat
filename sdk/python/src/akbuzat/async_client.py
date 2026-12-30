"""Asynchronous Akbuzat API v1 client (asyncio, zero external dependencies)."""

from __future__ import annotations

import asyncio
import json
import ssl
import time
from collections.abc import AsyncIterator, Callable, Mapping
from pathlib import Path
from typing import Any

from .client import AkbuzatClient
from .env import AkbuzatEnv, read_akbuzat_env
from .errors import AkbuzatConfigError, AkbuzatRpcError, AkbuzatTransportError
from .lifecycle import AsyncLease
from .types import (
    ApiMethodDescription,
    ApiSchema,
    AppLogsResponse,
    AppMetrics,
    ClientQrResult,
    ConfigReloadResult,
    EventMessage,
    LeaseGrant,
    LeaseInfo,
    PairedClientSummary,
    SelfInfo,
    TrayActionEvent,
    TrayListResponse,
    TrayState,
)
from .ws import AsyncWebSocket


class AsyncSubscription:
    """Active asynchronous event subscription over WebSocket."""

    def __init__(self, topic: str, ws: AsyncWebSocket) -> None:
        self.topic = topic
        self._ws = ws
        self._closed = False

    @property
    def closed(self) -> bool:
        return self._closed

    async def __aiter__(self) -> AsyncIterator[EventMessage]:
        try:
            while not self._closed:
                raw = await self._ws.recv_text()
                if raw is None:
                    break
                msg = json.loads(raw)
                if msg.get("method") == "events.message":
                    params = msg.get("params")
                    if isinstance(params, dict) and params.get("topic") == self.topic:
                        yield params  # type: ignore[misc]
        finally:
            await self.close()

    async def close(self) -> None:
        if self._closed:
            return
        self._closed = True
        await self._ws.close()

    async def __aenter__(self) -> AsyncSubscription:
        return self

    async def __aexit__(self, _exc_type: Any, _exc: Any, _tb: Any) -> None:
        await self.close()


class _AsyncApiNamespace:
    def __init__(self, client: AsyncAkbuzatClient) -> None:
        self._client = client

    async def methods(self) -> list[str]:
        return await self._client.rpc("api.methods")

    async def describe(self, method: str) -> ApiMethodDescription:
        return await self._client.rpc("api.describe", {"method": method})

    async def schema(self) -> ApiSchema:
        return await self._client.rpc("api.schema")


class _AsyncSelfNamespace:
    def __init__(self, client: AsyncAkbuzatClient) -> None:
        self._client = client

    async def get(self) -> SelfInfo:
        return await self._client.rpc("self.get")


class _AsyncDesktopNamespace:
    def __init__(self, client: AsyncAkbuzatClient) -> None:
        self._client = client

    async def install(self, app_id: str) -> dict[str, Any]:
        return await self._client.rpc("desktop.install", {"id": app_id})

    async def uninstall(self, app_id: str) -> dict[str, Any]:
        return await self._client.rpc("desktop.uninstall", {"id": app_id})


class _AsyncAppsNamespace:
    def __init__(self, client: AsyncAkbuzatClient) -> None:
        self._client = client

    async def list(self) -> list[str]:
        return await self._client.rpc("apps.list")

    async def get(self, app_id: str) -> dict[str, Any]:
        return await self._client.rpc("apps.get", {"id": app_id})

    async def open(
        self,
        app_id: str,
        *,
        path: str | None = None,
        mode: str | None = None,
        browser: str | None = None,
        width: int | None = None,
        height: int | None = None,
        profile: str | None = None,
    ) -> dict[str, Any]:
        params: dict[str, Any] = {"id": app_id}
        if path is not None:
            params["path"] = path
        if mode is not None:
            params["mode"] = mode
        if browser is not None:
            params["browser"] = browser
        if width is not None:
            params["width"] = width
        if height is not None:
            params["height"] = height
        if profile is not None:
            params["profile"] = profile
        return await self._client.rpc("apps.open", params)

    async def start(self, app_id: str) -> dict[str, Any]:
        return await self._client.rpc("apps.start", {"id": app_id})

    async def stop(self, app_id: str) -> dict[str, Any]:
        return await self._client.rpc("apps.stop", {"id": app_id})

    async def logs(self, app_id: str, *, tail: int | None = None) -> AppLogsResponse:
        params: dict[str, Any] = {"id": app_id}
        if tail is not None:
            params["tail"] = tail
        return await self._client.rpc("apps.logs", params)

    async def metrics(self, app_id: str) -> AppMetrics:
        return await self._client.rpc("apps.metrics", {"id": app_id})

    async def add(self, config: dict[str, Any], *, persist: bool = True) -> dict[str, Any]:
        return await self._client.rpc("apps.add", {"config": config, "persist": persist})

    async def remove(self, app_id: str, *, persist: bool = True) -> dict[str, Any]:
        return await self._client.rpc("apps.remove", {"id": app_id, "persist": persist})


class _AsyncConfigNamespace:
    def __init__(self, client: AsyncAkbuzatClient) -> None:
        self._client = client

    async def reload(self) -> ConfigReloadResult:
        return await self._client.rpc("config.reload")


class _AsyncAutostartNamespace:
    def __init__(self, client: AsyncAkbuzatClient) -> None:
        self._client = client

    async def status(self) -> dict[str, Any]:
        return await self._client.rpc("autostart.status")

    async def run(self, *, force: bool = True) -> dict[str, Any]:
        return await self._client.rpc("autostart.run", {"force": force})

    async def set(
        self,
        app_id: str,
        *,
        enabled: bool | None = None,
        order: int | None = None,
        delay_seconds: int | None = None,
        restart: str | None = None,
        restart_delay_seconds: int | None = None,
        max_restarts: int | None = None,
        clear_max_restarts: bool = False,
        persist: bool = True,
    ) -> dict[str, Any]:
        params: dict[str, Any] = {"id": app_id, "persist": persist}
        if enabled is not None:
            params["enabled"] = enabled
        if order is not None:
            params["order"] = order
        if delay_seconds is not None:
            params["delaySeconds"] = delay_seconds
        if restart is not None:
            params["restart"] = restart
        if restart_delay_seconds is not None:
            params["restartDelaySeconds"] = restart_delay_seconds
        if clear_max_restarts:
            params["maxRestarts"] = None
        elif max_restarts is not None:
            params["maxRestarts"] = max_restarts
        return await self._client.rpc("autostart.set", params)

    async def wait(self, *, timeout: float = 60.0, poll_interval: float = 0.25) -> dict[str, Any]:
        deadline = time.monotonic() + timeout
        while True:
            st = await self.status()
            if not st.get("running", False):
                return st
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError(f"Timed out waiting for autostart run #{st.get('runId')} after {timeout}s")
            await asyncio.sleep(min(poll_interval, remaining))


class _AsyncLifecycleNamespace:
    def __init__(self, client: AsyncAkbuzatClient) -> None:
        self._client = client

    async def list(self, *, app: str | None = None) -> list[LeaseInfo]:
        return await self._client.rpc("lifecycle.list", {"app": app} if app is not None else {})

    async def hold(
        self,
        reason: str,
        *,
        ttl: int = 60,
        prevent_sleep: bool = False,
        app: str | None = None,
        on_renew_error: Callable[[Exception], None] | None = None,
    ) -> AsyncLease:
        params: dict[str, Any] = {"reason": reason, "ttl": ttl}
        if prevent_sleep:
            params["preventSleep"] = True
        if app is not None:
            params["app"] = app
        grant: LeaseGrant = await self._client.rpc("lifecycle.hold", params)
        return AsyncLease(
            self._client.rpc,
            grant["id"],
            int(grant["ttl"]),
            reason,
            app=app,
            on_renew_error=on_renew_error,
        )

    async def renew(self, lease_id: str, *, app: str | None = None) -> LeaseGrant:
        params: dict[str, Any] = {"id": lease_id}
        if app is not None:
            params["app"] = app
        return await self._client.rpc("lifecycle.renew", params)

    async def release(self, lease_id: str, *, app: str | None = None) -> bool:
        params: dict[str, Any] = {"id": lease_id}
        if app is not None:
            params["app"] = app
        return await self._client.rpc("lifecycle.release", params)


class _AsyncPowerNamespace:
    def __init__(self, client: AsyncAkbuzatClient) -> None:
        self._client = client

    async def list(self, *, app: str | None = None) -> list[dict[str, Any]]:
        params = {"app": app} if app is not None else {}
        return await self._client.rpc("power.list", params)

    async def inhibit(
        self,
        reason: str,
        *,
        ttl: int | None = None,
        app: str | None = None,
    ) -> dict[str, Any]:
        params: dict[str, Any] = {"reason": reason}
        if ttl is not None:
            params["ttl"] = ttl
        if app is not None:
            params["app"] = app
        return await self._client.rpc("power.inhibit", params)

    async def renew(self, lease_id: str, *, app: str | None = None) -> dict[str, Any]:
        params: dict[str, Any] = {"id": lease_id}
        if app is not None:
            params["app"] = app
        return await self._client.rpc("power.renew", params)

    async def release(self, lease_id: str, *, app: str | None = None) -> bool:
        params: dict[str, Any] = {"id": lease_id}
        if app is not None:
            params["app"] = app
        return await self._client.rpc("power.release", params)


class _AsyncServicesNamespace:
    def __init__(self, client: AsyncAkbuzatClient) -> None:
        self._client = client

    async def list(self) -> list[str]:
        return await self._client.rpc("services.list")

    async def call(
        self,
        method: str,
        params: dict[str, Any] | None = None,
        *,
        operation: str | None = None,
        timeout: float | None = None,
    ) -> Any:
        payload: dict[str, Any] = {"method": method, "params": params or {}}
        if operation is not None:
            payload["operation"] = operation
        return await self._client.rpc("services.call", payload, timeout=timeout)

    async def cancel(self, operation_id: str) -> bool:
        return await self._client.rpc("services.cancel", {"id": operation_id})


class _AsyncEventsNamespace:
    def __init__(self, client: AsyncAkbuzatClient) -> None:
        self._client = client

    async def emit(self, topic: str, data: Any = None) -> bool:
        params: dict[str, Any] = {"topic": topic}
        if data is not None:
            params["data"] = data
        return await self._client.rpc("events.emit", params)

    async def subscribe(self, topic: str) -> AsyncSubscription:
        ws = await AsyncWebSocket.connect(
            self._client.api_url,
            self._client._sync._token,
            timeout=self._client.timeout,
            ssl_context=self._client._sync._ssl_context,
        )
        req_id = self._client._sync._next_id()
        try:
            await ws.send_text(
                json.dumps(
                    {
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "method": "events.subscribe",
                        "params": {"topic": topic},
                    }
                )
            )
            raw = await ws.recv_text()
            if raw is None:
                raise AkbuzatTransportError(
                    "WebSocket closed before subscription confirmation",
                    url=self._client.api_url,
                )
            reply = json.loads(raw)
            if "error" in reply and reply["error"]:
                err = reply["error"]
                raise AkbuzatRpcError(err["code"], err["message"], method="events.subscribe")
        except Exception:
            await ws.close()
            raise
        return AsyncSubscription(topic, ws)


class _AsyncSecretsNamespace:
    def __init__(self, client: AsyncAkbuzatClient) -> None:
        self._client = client

    async def available(self) -> bool:
        return await self._client.rpc("secrets.available", {})

    async def get(self, name: str) -> str | None:
        return await self._client.rpc("secrets.get", {"name": name})

    async def set(self, name: str, value: str) -> bool:
        return await self._client.rpc("secrets.set", {"name": name, "value": value})

    async def delete(self, name: str) -> bool:
        return await self._client.rpc("secrets.delete", {"name": name})


class _AsyncStorageNamespace:
    def __init__(self, client: AsyncAkbuzatClient) -> None:
        self._client = client

    async def info(self) -> dict[str, Any]:
        return await self._client.rpc("storage.info", {})

    async def get_user_folder(self, name: str) -> str:
        return await self._client.rpc("storage.getUserFolder", {"name": name})

    async def get_app_folder(self, name: str) -> str:
        return await self._client.rpc("storage.getAppFolder", {"name": name})


class _AsyncSystemNamespace:
    def __init__(self, client: AsyncAkbuzatClient) -> None:
        self._client = client

    async def info(self) -> dict[str, Any]:
        return await self._client.rpc("system.info", {})

    async def capabilities(self) -> dict[str, Any]:
        return await self._client.rpc("system.capabilities", {})


class _AsyncDialogsNamespace:
    def __init__(self, client: AsyncAkbuzatClient) -> None:
        self._client = client

    async def pick_directory(
        self,
        *,
        title: str | None = None,
        default_path: str | None = None,
    ) -> dict[str, Any]:
        params: dict[str, Any] = {}
        if title is not None:
            params["title"] = title
        if default_path is not None:
            params["defaultPath"] = default_path
        return await self._client.rpc("dialogs.pickDirectory", params)

    async def open_files(
        self,
        *,
        title: str | None = None,
        default_path: str | None = None,
        multiple: bool | None = None,
        filters: list[dict[str, Any]] | None = None,
    ) -> dict[str, Any]:
        params: dict[str, Any] = {}
        if title is not None:
            params["title"] = title
        if default_path is not None:
            params["defaultPath"] = default_path
        if multiple is not None:
            params["multiple"] = multiple
        if filters is not None:
            params["filters"] = filters
        return await self._client.rpc("dialogs.openFiles", params)

    async def save_file(
        self,
        *,
        title: str | None = None,
        default_path: str | None = None,
        default_name: str | None = None,
        filters: list[dict[str, Any]] | None = None,
    ) -> dict[str, Any]:
        params: dict[str, Any] = {}
        if title is not None:
            params["title"] = title
        if default_path is not None:
            params["defaultPath"] = default_path
        if default_name is not None:
            params["defaultName"] = default_name
        if filters is not None:
            params["filters"] = filters
        return await self._client.rpc("dialogs.saveFile", params)


class _AsyncShellNamespace:
    def __init__(self, client: AsyncAkbuzatClient) -> None:
        self._client = client

    async def open_external(self, url: str) -> bool:
        return await self._client.rpc("shell.openExternal", {"url": url})

    async def open_path(self, path: str) -> bool:
        return await self._client.rpc("shell.openPath", {"path": path})

    async def show_item_in_folder(self, path: str) -> bool:
        return await self._client.rpc("shell.showItemInFolder", {"path": path})

    async def trash_item(self, path: str) -> bool:
        return await self._client.rpc("shell.trashItem", {"path": path})


class _AsyncLaunchNamespace:
    def __init__(self, client: AsyncAkbuzatClient) -> None:
        self._client = client

    async def info(self, *, app: str | None = None) -> dict[str, Any]:
        params: dict[str, Any] = {}
        if app is not None:
            params["app"] = app
        return await self._client.rpc("launch.info", params)

    async def is_protocol_registered(
        self, scheme: str, *, app: str | None = None
    ) -> dict[str, Any]:
        params: dict[str, Any] = {"scheme": scheme}
        if app is not None:
            params["app"] = app
        return await self._client.rpc("launch.isProtocolRegistered", params)

    async def register_protocol(self, app_id: str, scheme: str) -> dict[str, Any]:
        return await self._client.rpc(
            "launch.registerProtocol", {"id": app_id, "scheme": scheme}
        )

    async def unregister_protocol(self, app_id: str, scheme: str) -> dict[str, Any]:
        return await self._client.rpc(
            "launch.unregisterProtocol", {"id": app_id, "scheme": scheme}
        )

    async def dispatch(
        self,
        app_id: str,
        *,
        url: str | None = None,
        files: list[str] | None = None,
        args: list[str] | None = None,
    ) -> dict[str, Any]:
        params: dict[str, Any] = {"id": app_id}
        if url is not None:
            params["url"] = url
        if files:
            params["files"] = files
        if args:
            params["args"] = args
        return await self._client.rpc("launch.dispatch", params)


class _AsyncWindowsNamespace:
    def __init__(self, client: AsyncAkbuzatClient) -> None:
        self._client = client

    async def open(
        self,
        *,
        app: str | None = None,
        path: str | None = None,
        mode: str | None = None,
        browser: str | None = None,
        width: int | None = None,
        height: int | None = None,
        profile: str | None = None,
    ) -> dict[str, Any]:
        params: dict[str, Any] = {}
        if app is not None:
            params["app"] = app
        if path is not None:
            params["path"] = path
        if mode is not None:
            params["mode"] = mode
        if browser is not None:
            params["browser"] = browser
        if width is not None:
            params["width"] = width
        if height is not None:
            params["height"] = height
        if profile is not None:
            params["profile"] = profile
        return await self._client.rpc("windows.open", params)


class _AsyncNotificationsNamespace:
    def __init__(self, client: AsyncAkbuzatClient) -> None:
        self._client = client

    async def show(
        self,
        id: str,
        title: str,
        *,
        body: str = "",
        path: str | None = None,
        action: dict[str, Any] | None = None,
    ) -> bool:
        params: dict[str, Any] = {"id": id, "title": title, "body": body}
        if action is not None:
            params["action"] = action
        elif path is not None:
            params["action"] = {"type": "open_url", "path": path}
        return await self._client.rpc("notifications.show", params)

    async def close(self, id: str) -> bool:
        return await self._client.rpc("notifications.close", {"id": id})


class _AsyncShortcutsNamespace:
    def __init__(self, client: AsyncAkbuzatClient) -> None:
        self._client = client

    async def capabilities(self) -> dict[str, Any]:
        return await self._client.rpc("shortcuts.capabilities", {})

    async def list(self) -> list[dict[str, Any]]:
        return await self._client.rpc("shortcuts.list", {})

    async def register(self, id: str, keys: str, *, mode: str | None = None) -> bool:
        params: dict[str, Any] = {"id": id, "keys": keys}
        if mode is not None:
            params["mode"] = mode
        return await self._client.rpc("shortcuts.register", params)

    async def unregister(self, id: str) -> bool:
        return await self._client.rpc("shortcuts.unregister", {"id": id})

    async def subscribe_actions(self) -> AsyncIterator[dict[str, Any]]:
        target_app = self._client.app_id or (await self._client.self.get()).get("app")
        if not target_app:
            raise AkbuzatConfigError("Missing AKBUZAT_APP_ID for shortcuts.subscribe_actions")
        sub = await self._client.events.subscribe(f"shortcuts.action.{target_app}")
        async with sub:
            async for msg in sub:
                yield msg["data"]


class _AsyncPermissionsNamespace:
    def __init__(self, client: AsyncAkbuzatClient) -> None:
        self._client = client

    async def query(self, name: str) -> dict[str, Any]:
        return await self._client.rpc("permissions.query", {"name": name})

    async def request(self, name: str, *, reason: str | None = None) -> dict[str, Any]:
        params: dict[str, Any] = {"name": name}
        if reason is not None:
            params["reason"] = reason
        return await self._client.rpc("permissions.request", params)

    async def subscribe_changes(self) -> AsyncIterator[dict[str, Any]]:
        target_app = self._client.app_id or (await self._client.self.get()).get("app")
        if not target_app:
            raise AkbuzatConfigError("Missing AKBUZAT_APP_ID for permissions.subscribe_changes")
        sub = await self._client.events.subscribe(f"permissions.changed.{target_app}")
        async with sub:
            async for msg in sub:
                yield msg["data"]


class _AsyncTrayNamespace:
    def __init__(self, client: AsyncAkbuzatClient) -> None:
        self._client = client

    async def list(self) -> TrayListResponse:
        return await self._client.rpc("tray.list")

    async def get(self, *, app: str | None = None) -> TrayState:
        return await self._client.rpc("tray.get", {"app": app} if app is not None else {})

    async def set(
        self,
        *,
        app: str | None = None,
        title: str | None = None,
        tooltip: str | None = None,
        icon: str | dict[str, str] | None = None,
        status: str | None = None,
        click: dict[str, Any] | None = None,
        items: list[dict[str, Any]] | None = None,
    ) -> TrayState:
        params: dict[str, Any] = {}
        if app is not None:
            params["app"] = app
        if title is not None:
            params["title"] = title
        if tooltip is not None:
            params["tooltip"] = tooltip
        if icon is not None:
            params["icon"] = icon
        if status is not None:
            params["status"] = status
        if click is not None:
            params["click"] = click
        if items is not None:
            params["items"] = items
        return await self._client.rpc("tray.set", params)

    async def clear(self, *, app: str | None = None) -> bool:
        return await self._client.rpc("tray.clear", {"app": app} if app is not None else {})

    async def subscribe_actions(self, *, app: str | None = None) -> AsyncIterator[TrayActionEvent]:
        target_app = app or self._client.app_id
        if not target_app:
            raise AkbuzatConfigError("Missing AKBUZAT_APP_ID (pass app=... or set AKBUZAT_APP_ID)")
        sub = await self._client.events.subscribe(f"tray.action.{target_app}")
        async with sub:
            async for msg in sub:
                yield msg["data"]


class _AsyncClientsNamespace:
    def __init__(self, client: AsyncAkbuzatClient) -> None:
        self._client = client

    async def list(self) -> list[PairedClientSummary]:
        return await self._client.rpc("clients.list")

    async def pair(
        self,
        client_id: str,
        *,
        hub: str,
        public_key: str,
        permissions: list[str] | None = None,
    ) -> dict[str, Any]:
        params: dict[str, Any] = {
            "id": client_id,
            "hub": hub,
            "publicKey": public_key,
        }
        if permissions is not None:
            params["permissions"] = permissions
        return await self._client.rpc("clients.pair", params)

    async def revoke(self, client_id: str) -> bool:
        return await self._client.rpc("clients.revoke", {"id": client_id})

    async def qr(self, client_id: str) -> ClientQrResult:
        return await self._client.rpc("clients.qr", {"id": client_id})


class AsyncAkbuzatClient:
    """Asyncio client for Akbuzat API v1 (JSON-RPC 2.0 over HTTP & WebSocket)."""

    def __init__(
        self,
        *,
        api_url: str | None = None,
        token: str | None = None,
        app_id: str | None = None,
        runtime_dir: str | Path | None = None,
        env: Mapping[str, str] | None = None,
        timeout: float | None = None,
        ssl_context: ssl.SSLContext | None = None,
    ) -> None:
        self._sync = AkbuzatClient(
            api_url=api_url,
            token=token,
            app_id=app_id,
            runtime_dir=runtime_dir,
            env=env,
            timeout=timeout,
            ssl_context=ssl_context,
        )
        self.api_url = self._sync.api_url
        self.app_id = self._sync.app_id
        self.env: AkbuzatEnv = self._sync.env
        self.timeout = self._sync.timeout

        self.api = _AsyncApiNamespace(self)
        self.self = _AsyncSelfNamespace(self)
        self.desktop = _AsyncDesktopNamespace(self)
        self.apps = _AsyncAppsNamespace(self)
        self.config = _AsyncConfigNamespace(self)
        self.autostart = _AsyncAutostartNamespace(self)
        self.lifecycle = _AsyncLifecycleNamespace(self)
        self.power = _AsyncPowerNamespace(self)
        self.services = _AsyncServicesNamespace(self)
        self.events = _AsyncEventsNamespace(self)
        self.secrets = _AsyncSecretsNamespace(self)
        self.storage = _AsyncStorageNamespace(self)
        self.system = _AsyncSystemNamespace(self)
        self.dialogs = _AsyncDialogsNamespace(self)
        self.shell = _AsyncShellNamespace(self)
        self.launch = _AsyncLaunchNamespace(self)
        self.windows = _AsyncWindowsNamespace(self)
        self.notifications = _AsyncNotificationsNamespace(self)
        self.shortcuts = _AsyncShortcutsNamespace(self)
        self.permissions = _AsyncPermissionsNamespace(self)
        self.tray = _AsyncTrayNamespace(self)
        self.clients = _AsyncClientsNamespace(self)

    @classmethod
    def from_env(
        cls,
        env: Mapping[str, str] | None = None,
        **kwargs: Any,
    ) -> AsyncAkbuzatClient:
        return cls(env=env, **kwargs)

    @classmethod
    def try_from_env(
        cls,
        env: Mapping[str, str] | None = None,
        **kwargs: Any,
    ) -> AsyncAkbuzatClient | None:
        parsed = read_akbuzat_env(env)
        has_app = bool(parsed.api_url and parsed.token)
        has_rt = bool(kwargs.get("runtime_dir") or parsed.runtime_dir)
        has_explicit = bool(kwargs.get("api_url") and kwargs.get("token"))
        if not (has_app or has_rt or has_explicit):
            return None
        try:
            return cls(env=env, **kwargs)
        except AkbuzatConfigError:
            return None

    @classmethod
    def from_runtime_dir(cls, runtime_dir: str | Path, **kwargs: Any) -> AsyncAkbuzatClient:
        return cls(runtime_dir=runtime_dir, **kwargs)

    async def rpc(
        self,
        method: str,
        params: dict[str, Any] | None = None,
        *,
        timeout: float | None = None,
    ) -> Any:
        return await asyncio.to_thread(self._sync.rpc, method, params, timeout=timeout)

    async def close(self) -> None:
        self._sync.close()

    async def __aenter__(self) -> AsyncAkbuzatClient:
        return self

    async def __aexit__(self, _exc_type: Any, _exc: Any, _tb: Any) -> None:
        await self.close()


def connect_optional_async(**kwargs: Any) -> AsyncAkbuzatClient | None:
    """Connects asynchronously to Akbuzat if credentials exist, or returns None when standalone."""
    return AsyncAkbuzatClient.try_from_env(**kwargs)
