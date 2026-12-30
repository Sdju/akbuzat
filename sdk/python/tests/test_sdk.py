from __future__ import annotations

import asyncio
import base64
import hashlib
import io
import json
import socket
import struct
import threading
import time
from pathlib import Path
from typing import Any

import pytest

from akbuzat import (
    AkbuzatClient,
    AkbuzatConfigError,
    AkbuzatRpcError,
    AkbuzatTransportError,
    AsyncAkbuzatClient,
    RpcErrorCode,
    ServiceRouter,
    TcpEndpoint,
    UnixEndpoint,
    connect_optional,
    connect_optional_async,
    is_running_in_akbuzat,
    parse_app_endpoint,
    read_akbuzat_env,
    run_stdio_service,
    tray_action_open_url,
    tray_action_open_window,
    tray_icon_from_png_bytes,
    tray_item,
    tray_separator,
    verify_service_token,
)


# ---------------------------------------------------------------------------
# Minimal RFC 6455 WebSocket + HTTP JSON-RPC mock daemon for tests
# ---------------------------------------------------------------------------


def _ws_encode_text(text: str) -> bytes:
    payload = text.encode("utf-8")
    n = len(payload)
    if n < 126:
        header = bytes([0x81, n])
    elif n < 65536:
        header = struct.pack("!BBH", 0x81, 126, n)
    else:
        header = struct.pack("!BBQ", 0x81, 127, n)
    return header + payload


def _recv_exact(sock: socket.socket, n: int) -> bytes:
    buf = bytearray()
    while len(buf) < n:
        chunk = sock.recv(n - len(buf))
        if not chunk:
            raise EOFError
        buf.extend(chunk)
    return bytes(buf)


def _ws_read_frame(sock: socket.socket) -> tuple[int, bytes] | None:
    try:
        h = _recv_exact(sock, 2)
        opcode = h[0] & 0x0F
        masked = (h[1] & 0x80) != 0
        n = h[1] & 0x7F
        if n == 126:
            n = struct.unpack("!H", _recv_exact(sock, 2))[0]
        elif n == 127:
            n = struct.unpack("!Q", _recv_exact(sock, 8))[0]
        mask = _recv_exact(sock, 4) if masked else None
        payload = _recv_exact(sock, n)
        if mask is not None:
            payload = bytes(b ^ mask[i % 4] for i, b in enumerate(payload))
        return opcode, payload
    except (EOFError, OSError):
        return None


class MockDaemon:
    def __init__(self, expected_token: str = "test-token") -> None:
        self.expected_token = expected_token
        self.leases: dict[str, dict[str, Any]] = {}
        self._lease_seq = 0
        self._autostart_polls = 0
        self._ws_clients: list[tuple[socket.socket, set[str]]] = []
        self._lock = threading.Lock()
        self._sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        self._sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        self._sock.bind(("127.0.0.1", 0))
        self._sock.listen(16)
        self._port = self._sock.getsockname()[1]
        self.api_url = f"http://127.0.0.1:{self._port}/api/v1/rpc"
        self._stop = False
        self._thread = threading.Thread(target=self._accept_loop, daemon=True)
        self._thread.start()

    def close(self) -> None:
        self._stop = True
        try:
            self._sock.close()
        except OSError:
            pass
        with self._lock:
            for conn, _ in self._ws_clients:
                try:
                    conn.close()
                except OSError:
                    pass
            self._ws_clients.clear()

    def broadcast(self, topic: str, source: str | None, data: Any) -> None:
        frame = _ws_encode_text(
            json.dumps(
                {
                    "jsonrpc": "2.0",
                    "method": "events.message",
                    "params": {"topic": topic, "source": source, "data": data},
                }
            )
        )
        with self._lock:
            for conn, topics in list(self._ws_clients):
                if topic in topics:
                    try:
                        conn.sendall(frame)
                    except OSError:
                        pass

    def _accept_loop(self) -> None:
        while not self._stop:
            try:
                conn, _ = self._sock.accept()
            except OSError:
                break
            threading.Thread(target=self._handle_conn, args=(conn,), daemon=True).start()

    def _handle_conn(self, conn: socket.socket) -> None:
        try:
            raw = bytearray()
            while b"\r\n\r\n" not in raw:
                chunk = conn.recv(4096)
                if not chunk:
                    conn.close()
                    return
                raw.extend(chunk)
            header_end = raw.index(b"\r\n\r\n")
            head_text = raw[:header_end].decode("latin-1")
            rest = bytes(raw[header_end + 4 :])
            lines = head_text.split("\r\n")
            req_line = lines[0].split(" ")
            method = req_line[0]
            headers: dict[str, str] = {}
            for line in lines[1:]:
                if ":" in line:
                    k, v = line.split(":", 1)
                    headers[k.strip().lower()] = v.strip()

            if headers.get("authorization") != f"Bearer {self.expected_token}":
                conn.sendall(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n")
                conn.close()
                return

            if headers.get("upgrade", "").lower() == "websocket":
                key = headers["sec-websocket-key"]
                accept = base64.b64encode(
                    hashlib.sha1((key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").encode()).digest()
                ).decode()
                conn.sendall(
                    (
                        "HTTP/1.1 101 Switching Protocols\r\n"
                        "Upgrade: websocket\r\n"
                        "Connection: Upgrade\r\n"
                        f"Sec-WebSocket-Accept: {accept}\r\n\r\n"
                    ).encode()
                )
                topics: set[str] = set()
                with self._lock:
                    self._ws_clients.append((conn, topics))
                try:
                    while True:
                        frame = _ws_read_frame(conn)
                        if frame is None:
                            break
                        opcode, payload = frame
                        if opcode == 0x8:
                            break
                        if opcode == 0x1:
                            msg = json.loads(payload.decode("utf-8"))
                            m = msg.get("method")
                            topic = msg.get("params", {}).get("topic", "")
                            if m == "events.subscribe":
                                if topic == "forbidden":
                                    conn.sendall(
                                        _ws_encode_text(
                                            json.dumps(
                                                {
                                                    "jsonrpc": "2.0",
                                                    "id": msg["id"],
                                                    "error": {
                                                        "code": int(RpcErrorCode.PERMISSION_DENIED),
                                                        "message": "permission denied",
                                                    },
                                                }
                                            )
                                        )
                                    )
                                else:
                                    topics.add(topic)
                                    conn.sendall(
                                        _ws_encode_text(
                                            json.dumps({"jsonrpc": "2.0", "id": msg["id"], "result": True})
                                        )
                                    )
                finally:
                    with self._lock:
                        self._ws_clients = [(c, t) for c, t in self._ws_clients if c is not conn]
                    conn.close()
                return

            content_len = int(headers.get("content-length", "0"))
            body = bytearray(rest)
            while len(body) < content_len:
                chunk = conn.recv(content_len - len(body))
                if not chunk:
                    break
                body.extend(chunk)

            if method != "POST":
                conn.sendall(b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\n\r\n")
                conn.close()
                return

            req_json = json.loads(body.decode("utf-8"))
            resp_json = self._dispatch(req_json)
            resp_bytes = json.dumps(resp_json).encode("utf-8")
            conn.sendall(
                f"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {len(resp_bytes)}\r\nConnection: close\r\n\r\n".encode()
                + resp_bytes
            )
            conn.close()
        except Exception:
            try:
                conn.close()
            except OSError:
                pass

    def _dispatch(self, req: dict[str, Any]) -> dict[str, Any]:
        req_id = req.get("id")
        method = req.get("method")
        params = req.get("params", {})

        def ok(result: Any) -> dict[str, Any]:
            return {"jsonrpc": "2.0", "id": req_id, "result": result}

        def err(code: int, message: str) -> dict[str, Any]:
            return {"jsonrpc": "2.0", "id": req_id, "error": {"code": code, "message": message}}

        if method == "api.methods":
            return ok(["api.methods", "self.get", "apps.list"])
        if method == "api.describe":
            return ok({"method": params["method"], "params": "id"})
        if method == "api.schema":
            return ok({"version": 1, "methods": [{"method": "apps.list", "params": ""}]})
        if method == "self.get":
            return ok({"app": "myide", "admin": False, "permissions": ["lifecycle.hold", "tray.manage"]})
        if method == "apps.list":
            return ok(["myide", "postgres"])
        if method in ("desktop.install", "desktop.uninstall"):
            return ok({"id": params["id"], "installed": method == "desktop.install", "changed": True})
        if method == "apps.open":
            path = params.get("path") or "/"
            mode = params.get("mode") or "tab"
            return ok({
                "id": params["id"],
                "url": f"https://myide.ak.localhost{path}",
                "mode": mode,
                "requestedMode": mode,
                "browser": "xdg-open",
                "fallback": False,
            })
        if method == "windows.open":
            path = params.get("path") or "/"
            mode = params.get("mode") or "app"
            return ok({
                "id": params.get("app") or "myide",
                "url": f"https://myide.ak.localhost{path}",
                "mode": mode,
                "requestedMode": mode,
                "browser": "chromium",
                "fallback": False,
            })
        if method in ("apps.get", "apps.start", "apps.stop"):
            if params["id"] == "missing":
                return err(int(RpcErrorCode.NOT_FOUND), "unknown application")
            return ok({"id": params["id"], "running": method != "apps.stop"})
        if method == "apps.logs":
            return ok({"id": params["id"], "lines": [{"seq": 1, "tsMs": 1000, "stream": "stdout", "line": "hi"}]})
        if method == "apps.metrics":
            return ok({
                "id": params["id"],
                "running": True,
                "runtime": "process",
                "available": True,
                "source": "procfs",
                "sampledAtMs": 1000,
                "intervalMs": 2000,
                "cpuPercent": 12.5,
                "memoryBytes": 16_777_216,
                "processCount": 2,
                "reason": None,
            })
        if method == "apps.add":
            return ok({"id": params["config"]["id"], "added": True, "persisted": params.get("persist", True)})
        if method == "apps.remove":
            return ok({"id": params["id"], "removed": True, "persisted": params.get("persist", True)})
        if method == "config.reload":
            return ok({"reloaded": True, "added": [], "updated": ["myide"], "removed": []})
        if method == "autostart.status":
            self._autostart_polls += 1
            return ok({"enabled": True, "running": self._autostart_polls < 2, "runId": 1, "apps": []})
        if method == "autostart.run":
            return ok({"started": True, "runId": 2, "queued": ["postgres"]})
        if method == "autostart.set":
            return ok({"id": params["id"], "autostart": params.get("enabled", True), "restart": params.get("restart", "no")})
        if method == "lifecycle.hold":
            with self._lock:
                self._lease_seq += 1
                lid = f"lease-{self._lease_seq}"
                ttl = int(params.get("ttl", 60))
                self.leases[lid] = {"reason": params["reason"], "ttl": ttl, "renewals": 0}
            return ok({"id": lid, "ttl": ttl})
        if method == "lifecycle.renew":
            with self._lock:
                lease = self.leases.get(params["id"])
                if not lease:
                    return err(int(RpcErrorCode.NOT_FOUND), "unknown or expired lease")
                lease["renewals"] += 1
                return ok({"id": params["id"], "ttl": lease["ttl"]})
        if method == "lifecycle.release":
            with self._lock:
                if params["id"] not in self.leases:
                    return err(int(RpcErrorCode.NOT_FOUND), "unknown or expired lease")
                del self.leases[params["id"]]
            return ok(True)
        if method == "lifecycle.list":
            with self._lock:
                return ok(
                    [
                        {"id": k, "reason": v["reason"], "ttl": v["ttl"], "remainingMs": v["ttl"] * 1000}
                        for k, v in self.leases.items()
                    ]
                )
        if method == "power.inhibit":
            return ok({"id": "pwr-1", "ttl": int(params.get("ttl", 300)), "backend": "systemd-logind"})
        if method == "power.renew":
            return ok({"id": params["id"], "ttl": 300, "backend": "systemd-logind"})
        if method == "power.release":
            return ok(True)
        if method == "power.list":
            return ok([{"id": "pwr-1", "reason": "Training", "ttl": 300, "remainingMs": 299000, "backend": "systemd-logind"}])
        if method == "services.list":
            return ok(["echo.copy"])
        if method == "services.call":
            return ok(params.get("params", {}))
        if method == "services.cancel":
            return ok(True)
        if method == "events.emit":
            self.broadcast(params["topic"], "myide", params.get("data"))
            return ok(True)
        if method == "tray.list":
            return ok({"backend": "noop", "available": False, "apps": []})
        if method in ("tray.get", "tray.set"):
            return ok({"app": params.get("app", "myide"), "active": True, "dynamic": True, "backend": "noop", "available": False, "tray": {"title": params.get("title", "My IDE")}})
        if method == "secrets.get":
            return ok("fixture" if params["name"] == "key" else None)
        if method == "permissions.query":
            return ok({"name": params["name"], "state": "prompt", "declared": False})
        if method == "permissions.request":
            return ok({"id": "req-1", "name": params["name"], "status": "pending"})
        if method == "storage.info":
            return ok(
                {
                    "app": "myide",
                    "runtime": "process",
                    "containerized": False,
                    "appFolders": {
                        "data": "/tmp/ak/myide/data",
                        "config": "/tmp/ak/myide/config",
                        "cache": "/tmp/ak/myide/cache",
                        "logs": "/tmp/ak/myide/logs",
                    },
                    "userFolders": {
                        "downloads": "/home/u/Downloads",
                        "documents": "/home/u/Documents",
                        "desktop": None,
                    },
                }
            )
        if method == "storage.getUserFolder":
            return ok(f"/home/u/{params['name']}")
        if method == "storage.getAppFolder":
            return ok(f"/tmp/ak/myide/{params['name']}")
        if method == "system.info":
            return ok(
                {
                    "os": "linux",
                    "arch": "x86_64",
                    "locale": "ru-RU",
                    "locales": ["ru-RU", "en-US"],
                    "graphicalSession": True,
                    "sessionType": "wayland",
                    "desktop": "KDE",
                }
            )
        if method == "system.capabilities":
            return ok(
                {
                    "graphicalSession": True,
                    "capabilities": {
                        "storage": {
                            "available": True,
                            "osSupported": True,
                            "adapterAvailable": True,
                            "permitted": True,
                            "backend": "xdg-dirs",
                            "permissions": ["storage.appFolders", "storage.userFolders"],
                            "grantedPermissions": ["storage.appFolders"],
                        }
                    },
                }
            )
        if method == "dialogs.pickDirectory":
            return ok({"canceled": False, "path": "/tmp/project"})
        if method == "dialogs.openFiles":
            return ok({"canceled": False, "paths": ["/tmp/a.txt", "/tmp/b.txt"]})
        if method == "dialogs.saveFile":
            return ok({"canceled": False, "path": "/tmp/out.pdf"})
        if method in (
            "shell.openExternal",
            "shell.openPath",
            "shell.showItemInFolder",
            "shell.trashItem",
        ):
            return ok(True)
        if method == "launch.info":
            app = params.get("app") or "myide"
            return ok(
                {
                    "app": app,
                    "instanceId": app,
                    "startedAt": 1700000000000,
                    "protocols": ["projector"],
                }
            )
        if method == "launch.isProtocolRegistered":
            return ok(
                {
                    "app": params.get("app") or "myide",
                    "scheme": params["scheme"],
                    "registered": True,
                }
            )
        if method in ("launch.registerProtocol", "launch.unregisterProtocol"):
            return ok(
                {
                    "id": params["id"],
                    "scheme": params["scheme"],
                    "registered": method == "launch.registerProtocol",
                    "changed": True,
                }
            )
        if method == "launch.dispatch":
            return ok(
                {
                    "id": "launch-2",
                    "app": params["id"],
                    "coldStart": False,
                    "openedBrowser": False,
                }
            )
        if method == "shortcuts.capabilities":
            return ok(
                {
                    "available": True,
                    "backend": "kglobalaccel",
                    "features": {
                        "register": True,
                        "hold": True,
                        "capture": False,
                        "mouse": False,
                        "scancodes": False,
                    },
                }
            )
        if method == "shortcuts.list":
            return ok(
                [
                    {
                        "app": "myide",
                        "id": "dictate",
                        "keys": "Ctrl+Alt+Space",
                        "mode": "hold",
                        "dynamic": True,
                        "status": "active",
                        "held": False,
                    }
                ]
            )
        if method in ("shortcuts.register", "shortcuts.unregister"):
            return ok(True)
        if method == "secrets.set":
            return ok(params == {"name": "key", "value": "fixture"})
        if method in ("secrets.available", "secrets.delete"):
            return ok(True)
        if method in ("tray.clear", "notifications.show", "notifications.close"):
            return ok(True)
        if method == "clients.list":
            return ok([])
        if method == "clients.pair":
            return ok({"invitation": {"hub": params["hub"], "route": "a" * 64, "public": [1] * 32}, "qrDataUrl": "data:image/png;base64,AA"})
        if method == "clients.revoke":
            return ok(True)
        if method == "clients.qr":
            return ok({"dataUrl": f"data:image/png;base64,{params['id']}"})
        return err(int(RpcErrorCode.METHOD_NOT_FOUND), "method not found")


@pytest.fixture()
def daemon() -> MockDaemon:
    d = MockDaemon()
    try:
        yield d
    finally:
        d.close()


# ---------------------------------------------------------------------------
# Tests
# ---------------------------------------------------------------------------


def test_env_and_credentials(tmp_path: Path) -> None:
    env = read_akbuzat_env(
        {
            "AKBUZAT_API": "http://127.0.0.1:4000/api/v1/rpc",
            "AKBUZAT_TOKEN": "tok",
            "AKBUZAT_APP_ID": "myide",
            "AKBUZAT_APP_DOMAINS": "myide.ak.localhost, *.ide.localhost",
            "AKBUZAT_PORT": "9000",
        }
    )
    assert env.is_managed is True
    assert env.app_domains == ("myide.ak.localhost", "*.ide.localhost")
    assert env.port == 9000
    assert is_running_in_akbuzat({}) is False

    assert connect_optional(env={}) is None
    assert connect_optional_async(env={}) is None

    (tmp_path / "client.json").write_text(
        json.dumps({"url": "http://127.0.0.1:9999/api/v1/rpc", "token": "op-secret"}),
        encoding="utf-8",
    )
    client = AkbuzatClient.from_runtime_dir(tmp_path)
    assert client.api_url == "http://127.0.0.1:9999/api/v1/rpc"

    with pytest.raises(AkbuzatConfigError):
        AkbuzatClient(env={})

    assert parse_app_endpoint("4123") == TcpEndpoint(host="127.0.0.1", port=4123)
    assert parse_app_endpoint("/tmp/app.sock") == UnixEndpoint(socket_path="/tmp/app.sock")
    assert parse_app_endpoint("", env={"AKBUZAT_PORT": "5001"}) == TcpEndpoint(host="127.0.0.1", port=5001)


def test_sync_client_full_api_leases_and_events(daemon: MockDaemon) -> None:
    with AkbuzatClient(api_url=daemon.api_url, token="test-token", app_id="myide") as client:
        assert "apps.list" in client.api.methods()
        assert client.api.schema()["version"] == 1
        assert client.self.get()["app"] == "myide"
        assert client.apps.list() == ["myide", "postgres"]
        assert client.desktop.install("myide")["installed"]
        assert client.apps.open("myide")["id"] == "myide"
        assert client.apps.open("myide", path="/settings", mode="tab")["url"] == "https://myide.ak.localhost/settings"
        win = client.windows.open(path="/editor", mode="app", width=1280, height=900)
        assert win["url"] == "https://myide.ak.localhost/editor"
        assert win["mode"] == "app"
        assert win["fallback"] is False
        assert tray_action_open_window("/editor") == {"type": "open_window", "path": "/editor"}
        assert client.notifications.show("job-win", "Done", action={"type": "open_window", "path": "/jobs/42"}) is True
        pwr = client.power.inhibit("Training", ttl=300)
        assert pwr["backend"] == "systemd-logind"
        assert len(client.power.list()) == 1
        assert client.power.renew(pwr["id"])["id"] == pwr["id"]
        assert client.power.release(pwr["id"]) is True
        assert not client.desktop.uninstall("myide")["installed"]
        assert client.apps.start("myide")["running"] is True
        assert client.apps.stop("myide")["running"] is False
        assert len(client.apps.logs("myide", tail=10)["lines"]) == 1
        metrics = client.apps.metrics("myide")
        assert metrics["available"] is True
        assert metrics["cpuPercent"] == 12.5
        assert metrics["processCount"] == 2
        assert client.apps.add({"id": "spa", "runtime": "static"})["added"] is True
        assert client.apps.remove("spa")["removed"] is True
        assert client.config.reload()["reloaded"] is True

        assert client.autostart.run()["started"] is True
        assert client.autostart.set("postgres", enabled=True, restart="on-failure")["restart"] == "on-failure"
        assert client.autostart.wait(timeout=2.0, poll_interval=0.01)["running"] is False

        assert client.services.list() == ["echo.copy"]
        assert client.services.call("echo.copy", {"v": 1}) == {"v": 1}
        assert client.clients.qr("phone")["dataUrl"] == "data:image/png;base64,phone"
        assert client.clients.revoke("phone") is True

        assert client.secrets.available() is True
        assert client.secrets.set("key", "fixture") is True
        assert client.secrets.get("key") == "fixture"
        assert client.secrets.get("missing") is None
        assert client.secrets.delete("key") is True
        assert client.notifications.show("job", "Done", path="/jobs") is True
        assert client.notifications.close("job") is True
        assert client.permissions.query("notifications.show")["state"] == "prompt"
        assert client.permissions.request("notifications.show", reason="Notify")["status"] == "pending"
        assert client.storage.info()["app"] == "myide"
        assert client.storage.get_user_folder("downloads") == "/home/u/downloads"
        assert client.storage.get_app_folder("data") == "/tmp/ak/myide/data"
        assert client.system.info()["locale"] == "ru-RU"
        assert client.system.capabilities()["capabilities"]["storage"]["available"] is True
        assert client.dialogs.pick_directory(title="Project") == {"canceled": False, "path": "/tmp/project"}
        assert client.dialogs.open_files(multiple=True) == {"canceled": False, "paths": ["/tmp/a.txt", "/tmp/b.txt"]}
        assert client.dialogs.save_file(default_name="out.pdf") == {"canceled": False, "path": "/tmp/out.pdf"}
        assert client.shell.open_external("https://example.com") is True
        assert client.shell.open_path("/tmp/out.pdf") is True
        assert client.shell.show_item_in_folder("/tmp/out.pdf") is True
        assert client.shell.trash_item("/tmp/out.pdf") is True
        assert client.launch.info()["app"] == "myide"
        assert client.launch.is_protocol_registered("projector")["registered"] is True
        assert client.launch.register_protocol("myide", "projector")["registered"] is True
        assert client.launch.unregister_protocol("myide", "projector")["registered"] is False
        assert (
            client.launch.dispatch("myide", url="projector://open?path=/tmp/demo")["app"]
            == "myide"
        )
        assert client.shortcuts.capabilities()["backend"] == "kglobalaccel"
        assert client.shortcuts.capabilities()["features"]["hold"] is True
        assert client.shortcuts.register("dictate", "Ctrl+Alt+Space", mode="hold") is True
        assert client.shortcuts.list()[0]["mode"] == "hold"
        assert client.shortcuts.unregister("dictate") is True
        tray_state = client.tray.set(
            title="My IDE",
            icon=tray_icon_from_png_bytes(b"\x89PNG"),
            items=[
                tray_item("open", "Open", action=tray_action_open_url("/")),
                tray_separator(),
                tray_item("sync", "Sync"),
            ],
        )
        assert tray_state["active"] is True
        assert client.tray.clear() is True

        with pytest.raises(AkbuzatRpcError) as exc_info:
            client.apps.get("missing")
        assert exc_info.value.is_not_found

        # Lease context manager + automatic background renewal
        with client.lifecycle.hold("Build", ttl=1) as lease:
            assert len(client.lifecycle.list()) == 1
            time.sleep(0.45)
            assert daemon.leases[lease.id]["renewals"] >= 1
        assert len(daemon.leases) == 0

        # WebSocket event subscription
        with client.events.subscribe("demo.done") as sub:
            threading.Timer(0.05, lambda: client.events.emit("demo.done", {"ok": True})).start()
            event = next(iter(sub))
            assert event["topic"] == "demo.done"
            assert event["data"] == {"ok": True}

        with pytest.raises(AkbuzatRpcError) as sub_err:
            client.events.subscribe("forbidden")
        assert sub_err.value.is_permission_denied

    bad = AkbuzatClient(api_url=daemon.api_url, token="wrong-token")
    with pytest.raises(AkbuzatTransportError) as t_err:
        bad.apps.list()
    assert t_err.value.status == 401


def test_async_client_leases_and_events(daemon: MockDaemon) -> None:
    async def run() -> None:
        async with AsyncAkbuzatClient(api_url=daemon.api_url, token="test-token", app_id="myide") as client:
            assert await client.secrets.available() is True
            assert await client.secrets.set("key", "fixture") is True
            assert await client.secrets.get("key") == "fixture"
            assert await client.secrets.get("missing") is None
            assert await client.secrets.delete("key") is True
            assert (await client.storage.info())["app"] == "myide"
            assert await client.storage.get_user_folder("downloads") == "/home/u/downloads"
            assert await client.storage.get_app_folder("data") == "/tmp/ak/myide/data"
            assert await client.dialogs.pick_directory(title="Project") == {"canceled": False, "path": "/tmp/project"}
            assert (await client.system.info())["locale"] == "ru-RU"
            assert (await client.system.capabilities())["capabilities"]["storage"]["available"] is True
            assert await client.dialogs.open_files(multiple=True) == {"canceled": False, "paths": ["/tmp/a.txt", "/tmp/b.txt"]}
            assert await client.dialogs.save_file(default_name="out.pdf") == {"canceled": False, "path": "/tmp/out.pdf"}
            assert await client.shell.open_external("https://example.com") is True
            assert await client.shell.open_path("/tmp/out.pdf") is True
            assert await client.shell.show_item_in_folder("/tmp/out.pdf") is True
            assert await client.shell.trash_item("/tmp/out.pdf") is True
            assert (await client.launch.info())["app"] == "myide"
            assert (await client.launch.is_protocol_registered("projector"))["registered"] is True
            assert (await client.launch.register_protocol("myide", "projector"))["registered"] is True
            assert (await client.launch.unregister_protocol("myide", "projector"))["registered"] is False
            assert (
                await client.launch.dispatch("myide", url="projector://open?path=/tmp/demo")
            )["app"] == "myide"
            assert (await client.shortcuts.capabilities())["backend"] == "kglobalaccel"
            assert await client.shortcuts.register("dictate", "Ctrl+Alt+Space", mode="hold") is True
            assert (await client.shortcuts.list())[0]["mode"] == "hold"
            assert await client.shortcuts.unregister("dictate") is True
            assert await client.notifications.show("job", "Done") is True
            assert await client.notifications.show("job-win", "Done", action=tray_action_open_window("/jobs/42")) is True
            assert await client.notifications.close("job") is True
            assert (await client.desktop.install("myide"))["installed"]
            assert (await client.apps.open("myide"))["id"] == "myide"
            assert (await client.apps.open("myide", path="/settings", mode="tab"))["url"] == "https://myide.ak.localhost/settings"
            win = await client.windows.open(path="/editor", mode="app", width=1280, height=900)
            assert win["url"] == "https://myide.ak.localhost/editor"
            assert win["mode"] == "app"
            pwr = await client.power.inhibit("Training", ttl=300)
            assert pwr["backend"] == "systemd-logind"
            assert len(await client.power.list()) == 1
            assert (await client.power.renew(pwr["id"]))["id"] == pwr["id"]
            assert await client.power.release(pwr["id"]) is True
            assert not (await client.desktop.uninstall("myide"))["installed"]
            assert await client.apps.list() == ["myide", "postgres"]
            assert (await client.apps.metrics("myide"))["cpuPercent"] == 12.5
            assert await client.services.call("echo.copy", {"async": True}) == {"async": True}

            async with await client.lifecycle.hold("AsyncBuild", ttl=1) as lease:
                await asyncio.sleep(0.45)
                assert daemon.leases[lease.id]["renewals"] >= 1
            assert len(daemon.leases) == 0

            async with await client.events.subscribe("demo.async") as sub:
                asyncio.create_task(client.events.emit("demo.async", {"step": 1}))
                async for event in sub:
                    assert event["data"] == {"step": 1}
                    break

    asyncio.run(run())


def test_service_router_wsgi_asgi_and_stdio() -> None:
    assert verify_service_token("Bearer tok-123", "tok-123") is True
    assert verify_service_token("Bearer wrong", "tok-123") is False
    assert verify_service_token(None, "tok-123") is False

    router = ServiceRouter(service_token="svc-secret")

    @router.method("echo")
    def echo(params: dict[str, Any]) -> dict[str, Any]:
        return {"echoed": params}

    @router.method("async_add")
    async def async_add(params: dict[str, Any]) -> dict[str, Any]:
        return {"sum": params["a"] + params["b"]}

    # WSGI test
    wsgi = router.wsgi_app()
    captured: dict[str, Any] = {}

    def start_response(status: str, headers: list[tuple[str, str]]) -> None:
        captured["status"] = status
        captured["headers"] = headers

    req_body = json.dumps({"jsonrpc": "2.0", "id": 1, "method": "echo", "params": {"x": 2}}).encode()
    res_unauth = wsgi({"REQUEST_METHOD": "POST", "wsgi.input": io.BytesIO(req_body)}, start_response)
    assert captured["status"].startswith("403")
    assert res_unauth == [b""]

    res_ok = wsgi(
        {
            "REQUEST_METHOD": "POST",
            "HTTP_AUTHORIZATION": "Bearer svc-secret",
            "wsgi.input": io.BytesIO(req_body),
        },
        start_response,
    )
    assert captured["status"].startswith("200")
    assert json.loads(res_ok[0]) == {"jsonrpc": "2.0", "id": 1, "result": {"echoed": {"x": 2}}}

    # ASGI test
    async def run_asgi() -> None:
        asgi = router.asgi_app()
        sent: list[dict[str, Any]] = []
        body = json.dumps({"jsonrpc": "2.0", "id": 2, "method": "async_add", "params": {"a": 3, "b": 4}}).encode()
        delivered = False

        async def receive() -> dict[str, Any]:
            nonlocal delivered
            if not delivered:
                delivered = True
                return {"type": "http.request", "body": body, "more_body": False}
            return {"type": "http.request", "body": b"", "more_body": False}

        async def send(msg: dict[str, Any]) -> None:
            sent.append(msg)

        await asgi(
            {
                "type": "http",
                "method": "POST",
                "headers": [(b"authorization", b"Bearer svc-secret")],
            },
            receive,
            send,
        )
        assert sent[0]["status"] == 200
        assert json.loads(sent[1]["body"]) == {"jsonrpc": "2.0", "id": 2, "result": {"sum": 7}}

    asyncio.run(run_asgi())

    # STDIO test
    stdin = io.StringIO(json.dumps({"jsonrpc": "2.0", "id": 9, "method": "echo", "params": {"ok": True}}) + "\n")
    stdout = io.StringIO()
    resp = run_stdio_service(router, stdin=stdin, stdout=stdout)
    assert resp == {"jsonrpc": "2.0", "id": 9, "result": {"echoed": {"ok": True}}}
    assert json.loads(stdout.getvalue().strip()) == resp


def test_dialog_timeouts(monkeypatch: pytest.MonkeyPatch) -> None:
    deadlines = []

    def respond(req, *, timeout):
        deadlines.append(timeout)
        return io.BytesIO(b'{"result": {}}')

    for timeout in (None, 7.0):
        client = AkbuzatClient(api_url="http://127.0.0.1/rpc", token="test-token", timeout=timeout)
        monkeypatch.setattr(client._opener, "open", respond)
        client.api.methods()
        client.dialogs.open_files()
        client.rpc("dialogs.saveFile", timeout=9.0)
    assert deadlines == [60, 330, 9, 7, 7, 9]
