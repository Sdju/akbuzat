"""TypedDict definitions and helper builders for Akbuzat API v1 payloads."""

from __future__ import annotations

import base64
from pathlib import Path
from typing import Any, Literal, TypedDict

JsonObject = dict[str, Any]

AppRuntime = Literal["process", "docker", "podman", "compose", "static"]
AppTransport = Literal["tcp", "unix", "none", "static"]
AppLifetime = Literal["tabs", "manual"]
ReadyCheck = Literal["http", "tcp", "none"]
PullPolicy = Literal["missing", "always", "never"]
RestartPolicy = Literal["no", "on-failure", "always"]
AutostartPhase = Literal[
    "pending",
    "waiting-deps",
    "delayed",
    "starting",
    "retrying",
    "running",
    "failed",
    "skipped",
    "stopped",
]
TrayStatus = Literal["active", "passive", "attention"]


class ApiMethodDescription(TypedDict):
    method: str
    params: str


class ApiSchema(TypedDict):
    version: int
    methods: list[ApiMethodDescription]


class SelfInfo(TypedDict):
    app: str | None
    admin: bool
    permissions: list[str]


class _LeaseGrantRequired(TypedDict):
    id: str
    ttl: int


class LeaseGrant(_LeaseGrantRequired, total=False):
    preventSleep: bool


class _LeaseInfoRequired(TypedDict):
    id: str
    reason: str
    ttl: int
    remainingMs: int


class LeaseInfo(_LeaseInfoRequired, total=False):
    preventSleep: bool


class PowerGrant(TypedDict):
    id: str
    ttl: int
    backend: str


class PowerLeaseInfo(TypedDict):
    id: str
    reason: str
    ttl: int
    remainingMs: int
    backend: str


class AppLogEntry(TypedDict):
    seq: int
    tsMs: int
    stream: Literal["stdout", "stderr"]
    line: str


class AppLogsResponse(TypedDict):
    id: str
    lines: list[AppLogEntry]


MetricsSource = Literal["procfs", "docker", "podman", "none"]


class AppMetrics(TypedDict):
    id: str
    running: bool
    runtime: AppRuntime
    available: bool
    source: MetricsSource
    sampledAtMs: int | None
    intervalMs: int
    cpuPercent: float | None
    memoryBytes: int | None
    processCount: int | None
    reason: str | None


class ConfigReloadResult(TypedDict):
    reloaded: bool
    added: list[str]
    updated: list[str]
    removed: list[str]


class TrayState(TypedDict):
    app: str
    active: bool
    dynamic: bool
    backend: str
    available: bool
    tray: dict[str, Any] | None


class TrayListResponse(TypedDict):
    backend: str
    available: bool
    apps: list[TrayState]


class TrayActionEvent(TypedDict, total=False):
    app: str
    kind: Literal["activate", "menu"]
    id: str
    data: Any


class EventMessage(TypedDict):
    topic: str
    source: str | None
    data: Any


class ClientQrResult(TypedDict):
    dataUrl: str


class PairedClientSummary(TypedDict):
    id: str
    hub: str
    routePrefix: str
    publicHex: str
    permissions: list[str]


# ---------------------------------------------------------------------------
# Ergonomic tray builders
# ---------------------------------------------------------------------------


def tray_icon_from_png_file(path: str | Path) -> dict[str, str]:
    """Reads a PNG file from disk and encodes it as a `{pngBase64}` tray icon."""
    raw = Path(path).read_bytes()
    return {"pngBase64": base64.b64encode(raw).decode("ascii")}


def tray_icon_from_png_bytes(data: bytes) -> dict[str, str]:
    """Encodes raw PNG bytes as a `{pngBase64}` tray icon."""
    return {"pngBase64": base64.b64encode(data).decode("ascii")}


def tray_separator() -> dict[str, Any]:
    """Creates a tray menu separator entry."""
    return {"separator": True}


def tray_item(
    item_id: str,
    label: str,
    *,
    enabled: bool | None = None,
    checked: bool | None = None,
    action: dict[str, Any] | None = None,
    items: list[dict[str, Any]] | None = None,
) -> dict[str, Any]:
    """Creates a tray menu item dictionary."""
    entry: dict[str, Any] = {"id": item_id, "label": label}
    if enabled is not None:
        entry["enabled"] = enabled
    if checked is not None:
        entry["checked"] = checked
    if action is not None:
        entry["action"] = action
    if items is not None:
        entry["items"] = items
    return entry


def tray_action_open_url(path: str = "/") -> dict[str, Any]:
    return {"type": "open_url", "path": path}


def tray_action_open_window(path: str = "/") -> dict[str, Any]:
    return {"type": "open_window", "path": path}


def tray_action_app_start() -> dict[str, Any]:
    return {"type": "app_start"}


def tray_action_app_stop() -> dict[str, Any]:
    return {"type": "app_stop"}


def tray_action_app_restart() -> dict[str, Any]:
    return {"type": "app_restart"}


def tray_action_event(event_id: str, data: Any = None) -> dict[str, Any]:
    action: dict[str, Any] = {"type": "event", "id": event_id}
    if data is not None:
        action["data"] = data
    return action
