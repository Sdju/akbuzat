"""Synchronous Akbuzat API v1 client covering all 33 JSON-RPC methods and WebSocket events."""

from __future__ import annotations

import itertools
import json
import ssl
import threading
import time
import urllib.error
import urllib.request
from collections.abc import Callable, Iterator, Mapping
from pathlib import Path
from typing import Any

from .env import AkbuzatEnv, read_akbuzat_env, resolve_credentials
from .errors import AkbuzatConfigError, AkbuzatRpcError, AkbuzatTransportError
from .lifecycle import Lease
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
from .ws import SyncWebSocket


class _NoRedirectHandler(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req: Any, fp: Any, code: int, msg: str, headers: Any, newurl: str) -> None:
        raise AkbuzatTransportError(f"Unexpected HTTP redirect ({code}) to {newurl}", status=code, url=req.full_url)


class Subscription:
    """Active synchronous event subscription over WebSocket."""

    def __init__(self, topic: str, ws: SyncWebSocket) -> None:
        self.topic = topic
        self._ws = ws
        self._closed = False

    @property
    def closed(self) -> bool:
        return self._closed

    def __iter__(self) -> Iterator[EventMessage]:
        try:
            while not self._closed:
                raw = self._ws.recv_text()
                if raw is None:
                    break
                msg = json.loads(raw)
                if msg.get("method") == "events.message":
                    params = msg.get("params")
                    if isinstance(params, dict) and params.get("topic") == self.topic:
                        yield params  # type: ignore[misc]
        finally:
            self.close()

    def close(self) -> None:
        if self._closed:
            return
        self._closed = True
        self._ws.close()

    def __enter__(self) -> Subscription:
        return self

    def __exit__(self, _exc_type: Any, _exc: Any, _tb: Any) -> None:
        self.close()


class _ApiNamespace:
    def __init__(self, client: AkbuzatClient) -> None:
        self._client = client

    def methods(self) -> list[str]:
        return self._client.rpc("api.methods")

    def describe(self, method: str) -> ApiMethodDescription:
        return self._client.rpc("api.describe", {"method": method})

    def schema(self) -> ApiSchema:
        return self._client.rpc("api.schema")


class _SelfNamespace:
    def __init__(self, client: AkbuzatClient) -> None:
        self._client = client

    def get(self) -> SelfInfo:
        return self._client.rpc("self.get")


class _DesktopNamespace:
    def __init__(self, client: AkbuzatClient) -> None:
        self._client = client

    def install(self, app_id: str) -> dict[str, Any]:
        return self._client.rpc("desktop.install", {"id": app_id})

    def uninstall(self, app_id: str) -> dict[str, Any]:
        return self._client.rpc("desktop.uninstall", {"id": app_id})


class _AppsNamespace:
    def __init__(self, client: AkbuzatClient) -> None:
        self._client = client

    def list(self) -> list[str]:
        return self._client.rpc("apps.list")

    def get(self, app_id: str) -> dict[str, Any]:
        return self._client.rpc("apps.get", {"id": app_id})

    def open(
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
        return self._client.rpc("apps.open", params)

    def start(self, app_id: str) -> dict[str, Any]:
        return self._client.rpc("apps.start", {"id": app_id})

    def stop(self, app_id: str) -> dict[str, Any]:
        return self._client.rpc("apps.stop", {"id": app_id})

    def logs(self, app_id: str, *, tail: int | None = None) -> AppLogsResponse:
        params: dict[str, Any] = {"id": app_id}
        if tail is not None:
            params["tail"] = tail
        return self._client.rpc("apps.logs", params)

    def metrics(self, app_id: str) -> AppMetrics:
        return self._client.rpc("apps.metrics", {"id": app_id})

    def add(self, config: dict[str, Any], *, persist: bool = True) -> dict[str, Any]:
        return self._client.rpc("apps.add", {"config": config, "persist": persist})

    def remove(self, app_id: str, *, persist: bool = True) -> dict[str, Any]:
        return self._client.rpc("apps.remove", {"id": app_id, "persist": persist})


class _ConfigNamespace:
    def __init__(self, client: AkbuzatClient) -> None:
        self._client = client

    def reload(self) -> ConfigReloadResult:
        return self._client.rpc("config.reload")


class _AutostartNamespace:
    def __init__(self, client: AkbuzatClient) -> None:
        self._client = client

    def status(self) -> dict[str, Any]:
        return self._client.rpc("autostart.status")

    def run(self, *, force: bool = True) -> dict[str, Any]:
        return self._client.rpc("autostart.run", {"force": force})

    def set(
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
        return self._client.rpc("autostart.set", params)

    def wait(self, *, timeout: float = 60.0, poll_interval: float = 0.25) -> dict[str, Any]:
        deadline = time.monotonic() + timeout
        while True:
            st = self.status()
            if not st.get("running", False):
                return st
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError(f"Timed out waiting for autostart run #{st.get('runId')} after {timeout}s")
            time.sleep(min(poll_interval, remaining))


class _LifecycleNamespace:
    def __init__(self, client: AkbuzatClient) -> None:
        self._client = client

    def list(self, *, app: str | None = None) -> list[LeaseInfo]:
        params = {"app": app} if app is not None else {}
        return self._client.rpc("lifecycle.list", params)

    def hold(
        self,
        reason: str,
        *,
        ttl: int = 60,
        prevent_sleep: bool = False,
        app: str | None = None,
        on_renew_error: Callable[[Exception], None] | None = None,
    ) -> Lease:
        params: dict[str, Any] = {"reason": reason, "ttl": ttl}
        if prevent_sleep:
            params["preventSleep"] = True
        if app is not None:
            params["app"] = app
        grant: LeaseGrant = self._client.rpc("lifecycle.hold", params)
        return Lease(
            self._client.rpc,
            grant["id"],
            int(grant["ttl"]),
            reason,
            app=app,
            on_renew_error=on_renew_error,
        )

    def renew(self, lease_id: str, *, app: str | None = None) -> LeaseGrant:
        params: dict[str, Any] = {"id": lease_id}
        if app is not None:
            params["app"] = app
        return self._client.rpc("lifecycle.renew", params)

    def release(self, lease_id: str, *, app: str | None = None) -> bool:
        params: dict[str, Any] = {"id": lease_id}
        if app is not None:
            params["app"] = app
        return self._client.rpc("lifecycle.release", params)


class _PowerNamespace:
    def __init__(self, client: AkbuzatClient) -> None:
        self._client = client

    def list(self, *, app: str | None = None) -> list[dict[str, Any]]:
        params = {"app": app} if app is not None else {}
        return self._client.rpc("power.list", params)

    def inhibit(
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
        return self._client.rpc("power.inhibit", params)

    def renew(self, lease_id: str, *, app: str | None = None) -> dict[str, Any]:
        params: dict[str, Any] = {"id": lease_id}
        if app is not None:
            params["app"] = app
        return self._client.rpc("power.renew", params)

    def release(self, lease_id: str, *, app: str | None = None) -> bool:
        params: dict[str, Any] = {"id": lease_id}
        if app is not None:
            params["app"] = app
        return self._client.rpc("power.release", params)


class _ServicesNamespace:
    def __init__(self, client: AkbuzatClient) -> None:
        self._client = client

    def list(self) -> list[str]:
        return self._client.rpc("services.list")

    def call(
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
        return self._client.rpc("services.call", payload, timeout=timeout)

    def cancel(self, operation_id: str) -> bool:
        return self._client.rpc("services.cancel", {"id": operation_id})


class _EventsNamespace:
    def __init__(self, client: AkbuzatClient) -> None:
        self._client = client

    def emit(self, topic: str, data: Any = None) -> bool:
        params: dict[str, Any] = {"topic": topic}
        if data is not None:
            params["data"] = data
        return self._client.rpc("events.emit", params)

    def subscribe(self, topic: str) -> Subscription:
        ws = SyncWebSocket(
            self._client.api_url,
            self._client._token,
            timeout=self._client.timeout,
            ssl_context=self._client._ssl_context,
        )
        req_id = self._client._next_id()
        try:
            ws.send_text(
                json.dumps(
                    {
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "method": "events.subscribe",
                        "params": {"topic": topic},
                    }
                )
            )
            raw = ws.recv_text()
            if raw is None:
                raise AkbuzatTransportError("WebSocket closed before subscription confirmation", url=self._client.api_url)
            reply = json.loads(raw)
            if "error" in reply and reply["error"]:
                err = reply["error"]
                raise AkbuzatRpcError(err["code"], err["message"], method="events.subscribe")
        except Exception:
            ws.close()
            raise
        return Subscription(topic, ws)


class _SecretsNamespace:
    def __init__(self, client: AkbuzatClient) -> None:
        self._client = client

    def available(self) -> bool:
        return self._client.rpc("secrets.available", {})

    def get(self, name: str) -> str | None:
        return self._client.rpc("secrets.get", {"name": name})

    def set(self, name: str, value: str) -> bool:
        return self._client.rpc("secrets.set", {"name": name, "value": value})

    def delete(self, name: str) -> bool:
        return self._client.rpc("secrets.delete", {"name": name})


class _StorageNamespace:
    def __init__(self, client: AkbuzatClient) -> None:
        self._client = client

    def info(self) -> dict[str, Any]:
        return self._client.rpc("storage.info", {})

    def get_user_folder(self, name: str) -> str:
        return self._client.rpc("storage.getUserFolder", {"name": name})

    def get_app_folder(self, name: str) -> str:
        return self._client.rpc("storage.getAppFolder", {"name": name})


class _SystemNamespace:
    def __init__(self, client: AkbuzatClient) -> None:
        self._client = client

    def info(self) -> dict[str, Any]:
        return self._client.rpc("system.info", {})

    def capabilities(self) -> dict[str, Any]:
        return self._client.rpc("system.capabilities", {})


class _DialogsNamespace:
    def __init__(self, client: AkbuzatClient) -> None:
        self._client = client

    def pick_directory(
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
        return self._client.rpc("dialogs.pickDirectory", params)

    def open_files(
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
        return self._client.rpc("dialogs.openFiles", params)

    def save_file(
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
        return self._client.rpc("dialogs.saveFile", params)


class _ShellNamespace:
    def __init__(self, client: AkbuzatClient) -> None:
        self._client = client

    def open_external(self, url: str) -> bool:
        return self._client.rpc("shell.openExternal", {"url": url})

    def open_path(self, path: str) -> bool:
        return self._client.rpc("shell.openPath", {"path": path})

    def show_item_in_folder(self, path: str) -> bool:
        return self._client.rpc("shell.showItemInFolder", {"path": path})

    def trash_item(self, path: str) -> bool:
        return self._client.rpc("shell.trashItem", {"path": path})


class _LaunchNamespace:
    def __init__(self, client: AkbuzatClient) -> None:
        self._client = client

    def info(self, *, app: str | None = None) -> dict[str, Any]:
        params: dict[str, Any] = {}
        if app is not None:
            params["app"] = app
        return self._client.rpc("launch.info", params)

    def is_protocol_registered(self, scheme: str, *, app: str | None = None) -> dict[str, Any]:
        params: dict[str, Any] = {"scheme": scheme}
        if app is not None:
            params["app"] = app
        return self._client.rpc("launch.isProtocolRegistered", params)

    def register_protocol(self, app_id: str, scheme: str) -> dict[str, Any]:
        return self._client.rpc("launch.registerProtocol", {"id": app_id, "scheme": scheme})

    def unregister_protocol(self, app_id: str, scheme: str) -> dict[str, Any]:
        return self._client.rpc("launch.unregisterProtocol", {"id": app_id, "scheme": scheme})

    def dispatch(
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
        return self._client.rpc("launch.dispatch", params)


class _WindowsNamespace:
    def __init__(self, client: AkbuzatClient) -> None:
        self._client = client

    def open(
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
        return self._client.rpc("windows.open", params)


class _NotificationsNamespace:
    def __init__(self, client: AkbuzatClient) -> None:
        self._client = client

    def show(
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
        return self._client.rpc("notifications.show", params)

    def close(self, id: str) -> bool:
        return self._client.rpc("notifications.close", {"id": id})


class _ShortcutsNamespace:
    def __init__(self, client: AkbuzatClient) -> None:
        self._client = client

    def capabilities(self) -> dict[str, Any]:
        return self._client.rpc("shortcuts.capabilities", {})

    def list(self) -> list[dict[str, Any]]:
        return self._client.rpc("shortcuts.list", {})

    def register(self, id: str, keys: str, *, mode: str | None = None) -> bool:
        params: dict[str, Any] = {"id": id, "keys": keys}
        if mode is not None:
            params["mode"] = mode
        return self._client.rpc("shortcuts.register", params)

    def unregister(self, id: str) -> bool:
        return self._client.rpc("shortcuts.unregister", {"id": id})

    def subscribe_actions(self) -> Iterator[dict[str, Any]]:
        target_app = self._client.app_id or self._client.self.get().get("app")
        if not target_app:
            raise AkbuzatConfigError("Missing AKBUZAT_APP_ID for shortcuts.subscribe_actions")
        sub = self._client.events.subscribe(f"shortcuts.action.{target_app}")
        with sub:
            for msg in sub:
                yield msg["data"]


class _PermissionsNamespace:
    def __init__(self, client: AkbuzatClient) -> None:
        self._client = client

    def query(self, name: str) -> dict[str, Any]:
        return self._client.rpc("permissions.query", {"name": name})

    def request(self, name: str, *, reason: str | None = None) -> dict[str, Any]:
        params: dict[str, Any] = {"name": name}
        if reason is not None:
            params["reason"] = reason
        return self._client.rpc("permissions.request", params)

    def subscribe_changes(self) -> Iterator[dict[str, Any]]:
        target_app = self._client.app_id or self._client.self.get().get("app")
        if not target_app:
            raise AkbuzatConfigError("Missing AKBUZAT_APP_ID for permissions.subscribe_changes")
        sub = self._client.events.subscribe(f"permissions.changed.{target_app}")
        with sub:
            for msg in sub:
                yield msg["data"]


class _TrayNamespace:
    def __init__(self, client: AkbuzatClient) -> None:
        self._client = client

    def list(self) -> TrayListResponse:
        return self._client.rpc("tray.list")

    def get(self, *, app: str | None = None) -> TrayState:
        return self._client.rpc("tray.get", {"app": app} if app is not None else {})

    def set(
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
        return self._client.rpc("tray.set", params)

    def clear(self, *, app: str | None = None) -> bool:
        return self._client.rpc("tray.clear", {"app": app} if app is not None else {})

    def subscribe_actions(self, *, app: str | None = None) -> Iterator[TrayActionEvent]:
        target_app = app or self._client.app_id
        if not target_app:
            raise AkbuzatConfigError("Missing AKBUZAT_APP_ID (pass app=... or set AKBUZAT_APP_ID)")
        sub = self._client.events.subscribe(f"tray.action.{target_app}")
        with sub:
            for msg in sub:
                yield msg["data"]


class _ClientsNamespace:
    def __init__(self, client: AkbuzatClient) -> None:
        self._client = client

    def list(self) -> list[PairedClientSummary]:
        return self._client.rpc("clients.list")

    def pair(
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
        return self._client.rpc("clients.pair", params)

    def revoke(self, client_id: str) -> bool:
        return self._client.rpc("clients.revoke", {"id": client_id})

    def qr(self, client_id: str) -> ClientQrResult:
        return self._client.rpc("clients.qr", {"id": client_id})


class AkbuzatClient:
    """Synchronous client for Akbuzat API v1 (JSON-RPC 2.0 over HTTP & WebSocket)."""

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
        creds = resolve_credentials(
            api_url=api_url,
            token=token,
            app_id=app_id,
            runtime_dir=runtime_dir,
            env=env,
        )
        self.api_url = creds.api_url
        self._token = creds.token
        self.app_id = creds.app_id
        self.env: AkbuzatEnv = creds.env
        self.timeout = 60.0 if timeout is None else timeout
        self._dialog_timeout = 330.0 if timeout is None else timeout
        self._ssl_context = ssl_context
        self._id_counter = itertools.count(1)
        self._id_lock = threading.Lock()

        handlers: list[Any] = [
            _NoRedirectHandler(),
            urllib.request.ProxyHandler({}),
        ]
        if ssl_context is not None:
            handlers.append(urllib.request.HTTPSHandler(context=ssl_context))
        self._opener = urllib.request.build_opener(*handlers)

        self.api = _ApiNamespace(self)
        self.self = _SelfNamespace(self)
        self.desktop = _DesktopNamespace(self)
        self.apps = _AppsNamespace(self)
        self.config = _ConfigNamespace(self)
        self.autostart = _AutostartNamespace(self)
        self.lifecycle = _LifecycleNamespace(self)
        self.power = _PowerNamespace(self)
        self.services = _ServicesNamespace(self)
        self.events = _EventsNamespace(self)
        self.secrets = _SecretsNamespace(self)
        self.storage = _StorageNamespace(self)
        self.system = _SystemNamespace(self)
        self.dialogs = _DialogsNamespace(self)
        self.shell = _ShellNamespace(self)
        self.launch = _LaunchNamespace(self)
        self.windows = _WindowsNamespace(self)
        self.notifications = _NotificationsNamespace(self)
        self.shortcuts = _ShortcutsNamespace(self)
        self.permissions = _PermissionsNamespace(self)
        self.tray = _TrayNamespace(self)
        self.clients = _ClientsNamespace(self)

    @classmethod
    def from_env(
        cls,
        env: Mapping[str, str] | None = None,
        **kwargs: Any,
    ) -> AkbuzatClient:
        return cls(env=env, **kwargs)

    @classmethod
    def try_from_env(
        cls,
        env: Mapping[str, str] | None = None,
        **kwargs: Any,
    ) -> AkbuzatClient | None:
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
    def from_runtime_dir(cls, runtime_dir: str | Path, **kwargs: Any) -> AkbuzatClient:
        return cls(runtime_dir=runtime_dir, **kwargs)

    def _next_id(self) -> int:
        with self._id_lock:
            return next(self._id_counter)

    def rpc(
        self,
        method: str,
        params: dict[str, Any] | None = None,
        *,
        timeout: float | None = None,
    ) -> Any:
        req_id = self._next_id()
        body = json.dumps(
            {
                "jsonrpc": "2.0",
                "id": req_id,
                "method": method,
                "params": params or {},
            }
        ).encode("utf-8")
        req = urllib.request.Request(
            self.api_url,
            data=body,
            method="POST",
            headers={
                "Content-Type": "application/json",
                "Authorization": f"Bearer {self._token}",
            },
        )
        try:
            if timeout is None:
                timeout = self._dialog_timeout if method.startswith("dialogs.") else self.timeout
            with self._opener.open(req, timeout=timeout) as resp:
                raw = resp.read()
        except AkbuzatTransportError:
            raise
        except urllib.error.HTTPError as exc:
            raise AkbuzatTransportError(
                f"HTTP {exc.code} calling {method}",
                status=exc.code,
                url=self.api_url,
            ) from exc
        except (urllib.error.URLError, OSError, TimeoutError) as exc:
            raise AkbuzatTransportError(
                f"RPC transport error calling {method}: {exc}",
                url=self.api_url,
            ) from exc

        try:
            reply = json.loads(raw.decode("utf-8"))
        except (UnicodeDecodeError, json.JSONDecodeError) as exc:
            raise AkbuzatTransportError(
                f"Invalid JSON response calling {method}",
                url=self.api_url,
            ) from exc

        if isinstance(reply, dict) and reply.get("error"):
            err = reply["error"]
            raise AkbuzatRpcError(
                int(err.get("code", -32603)),
                str(err.get("message", "internal error")),
                method=method,
            )
        return reply.get("result")

    def close(self) -> None:
        pass

    def __enter__(self) -> AkbuzatClient:
        return self

    def __exit__(self, _exc_type: Any, _exc: Any, _tb: Any) -> None:
        self.close()


def connect_optional(**kwargs: Any) -> AkbuzatClient | None:
    """Connects to Akbuzat if credentials exist, or returns None when running standalone."""
    return AkbuzatClient.try_from_env(**kwargs)
