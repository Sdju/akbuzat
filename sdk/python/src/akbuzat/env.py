"""Environment variable parsing, operator `client.json` auto-discovery, and endpoint helpers."""

from __future__ import annotations

import json
import os
import subprocess
import sys
from collections.abc import Mapping
from dataclasses import dataclass
from pathlib import Path

from .errors import AkbuzatConfigError


@dataclass(frozen=True, slots=True)
class AkbuzatEnv:
    api_url: str | None
    token: str | None
    app_id: str | None
    instance_id: str | None
    service_token: str | None
    app_url: str | None
    app_domains: tuple[str, ...]
    port: int | None
    runtime_dir: str | None
    is_managed: bool


@dataclass(frozen=True, slots=True)
class ResolvedCredentials:
    api_url: str
    token: str
    app_id: str | None
    env: AkbuzatEnv


@dataclass(frozen=True, slots=True)
class TcpEndpoint:
    host: str
    port: int


@dataclass(frozen=True, slots=True)
class UnixEndpoint:
    socket_path: str


AppEndpoint = TcpEndpoint | UnixEndpoint


def _non_empty(value: str | None) -> str | None:
    if not isinstance(value, str):
        return None
    stripped = value.strip()
    return stripped or None


def read_akbuzat_env(env: Mapping[str, str] | None = None) -> AkbuzatEnv:
    """Reads all `AKBUZAT_*` environment variables into a structured snapshot."""
    source = os.environ if env is None else env
    api_url = _non_empty(source.get("AKBUZAT_API"))
    token = _non_empty(source.get("AKBUZAT_TOKEN"))
    app_id = _non_empty(source.get("AKBUZAT_APP_ID"))
    instance_id = _non_empty(source.get("AKBUZAT_INSTANCE_ID"))
    service_token = _non_empty(source.get("AKBUZAT_SERVICE_TOKEN"))
    app_url = _non_empty(source.get("AKBUZAT_APP_URL"))
    runtime_dir = _non_empty(source.get("AKBUZAT_RUNTIME"))
    raw_domains = _non_empty(source.get("AKBUZAT_APP_DOMAINS"))
    domains = (
        tuple(d.strip() for d in raw_domains.split(",") if d.strip())
        if raw_domains
        else ()
    )
    raw_port = _non_empty(source.get("AKBUZAT_PORT"))
    port = int(raw_port) if raw_port and raw_port.isdigit() else None

    return AkbuzatEnv(
        api_url=api_url,
        token=token,
        app_id=app_id,
        instance_id=instance_id,
        service_token=service_token,
        app_url=app_url,
        app_domains=domains,
        port=port,
        runtime_dir=runtime_dir,
        is_managed=bool(api_url and token and app_id),
    )


def is_running_in_akbuzat(env: Mapping[str, str] | None = None) -> bool:
    """Returns True when running as a managed Akbuzat application process."""
    return read_akbuzat_env(env).is_managed


def resolve_credentials(
    *,
    api_url: str | None = None,
    token: str | None = None,
    app_id: str | None = None,
    runtime_dir: str | Path | None = None,
    env: Mapping[str, str] | None = None,
) -> ResolvedCredentials:
    """Resolves Akbuzat RPC credentials in priority order:
    1. Explicit `api_url` + `token`
    2. `AKBUZAT_API` + `AKBUZAT_TOKEN` environment variables
    3. `client.json` inside `runtime_dir` or `AKBUZAT_RUNTIME`
    """
    parsed_env = read_akbuzat_env(env)
    resolved_app_id = _non_empty(app_id) or parsed_env.app_id

    explicit_url = _non_empty(api_url)
    explicit_token = _non_empty(token)
    if explicit_url or explicit_token:
        if not explicit_url or not explicit_token:
            raise AkbuzatConfigError("Both api_url and token must be provided together")
        return ResolvedCredentials(
            api_url=explicit_url,
            token=explicit_token,
            app_id=resolved_app_id,
            env=parsed_env,
        )

    if parsed_env.api_url or parsed_env.token:
        if not parsed_env.api_url or not parsed_env.token:
            raise AkbuzatConfigError(
                "Both AKBUZAT_API and AKBUZAT_TOKEN must be set when using environment credentials"
            )
        return ResolvedCredentials(
            api_url=parsed_env.api_url,
            token=parsed_env.token,
            app_id=resolved_app_id,
            env=parsed_env,
        )

    rt = str(runtime_dir) if runtime_dir is not None else parsed_env.runtime_dir
    rt = _non_empty(rt)
    if rt:
        client_json = Path(rt) / "client.json"
        try:
            data = json.loads(client_json.read_text(encoding="utf-8"))
        except OSError as exc:
            raise AkbuzatConfigError(
                f"Failed to read Akbuzat operator credentials from {client_json}"
            ) from exc
        except json.JSONDecodeError as exc:
            raise AkbuzatConfigError(f"Invalid JSON in {client_json}") from exc

        if isinstance(data, dict) and data.get("keyring") is True:
            try:
                data = json.loads(subprocess.check_output(
                    ["akbuzat", "--runtime", rt, "operator-token", "--json"],
                    stdin=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                ))
            except (OSError, subprocess.CalledProcessError, ValueError):
                raise AkbuzatConfigError("Cannot read OS credentials via akbuzat CLI") from None
        url_val = data.get("url") if isinstance(data, dict) else None
        tok_val = data.get("token") if isinstance(data, dict) else None
        if not isinstance(url_val, str) or not url_val or not isinstance(tok_val, str) or not tok_val:
            raise AkbuzatConfigError(f"Missing url or token in {client_json}")
        return ResolvedCredentials(
            api_url=url_val,
            token=tok_val,
            app_id=resolved_app_id,
            env=parsed_env,
        )

    raise AkbuzatConfigError(
        "Missing Akbuzat credentials: pass api_url/token, set AKBUZAT_API/AKBUZAT_TOKEN, "
        "or set AKBUZAT_RUNTIME"
    )


def parse_app_endpoint(
    arg: str | None = None,
    *,
    default_port: int = 8000,
    host: str = "127.0.0.1",
    env: Mapping[str, str] | None = None,
) -> AppEndpoint:
    """Parses a `{port}` or `{socket}` argument passed by Akbuzat in `sys.argv[1]`.

    Falls back to `AKBUZAT_PORT` or `default_port` when running standalone.
    """
    candidate = _non_empty(arg)
    if candidate is None and arg is None and len(sys.argv) > 1:
        candidate = _non_empty(sys.argv[1])

    if candidate is not None:
        if candidate.isdigit():
            port = int(candidate)
            if 1 <= port <= 65535:
                return TcpEndpoint(host=host, port=port)
            raise AkbuzatConfigError(f"Invalid port number: {candidate}")
        return UnixEndpoint(socket_path=candidate)

    parsed_env = read_akbuzat_env(env)
    if parsed_env.port is not None:
        return TcpEndpoint(host=host, port=parsed_env.port)

    return TcpEndpoint(host=host, port=default_port)
