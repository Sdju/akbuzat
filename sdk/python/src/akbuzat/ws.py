"""Minimal zero-dependency RFC 6455 WebSocket client (sync and asyncio) for Akbuzat RPC streaming."""

from __future__ import annotations

import asyncio
import base64
import hashlib
import os
import socket
import ssl
import struct
from urllib.parse import urlparse

from .errors import AkbuzatTransportError

_WS_GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"


def _ws_endpoint(api_url: str) -> tuple[bool, str, int, str, str]:
    parsed = urlparse(api_url)
    scheme = parsed.scheme.lower()
    if scheme in ("http", "ws"):
        use_tls = False
        default_port = 80
    elif scheme in ("https", "wss"):
        use_tls = True
        default_port = 443
    else:
        raise AkbuzatTransportError(f"Unsupported URL scheme for WebSocket: {scheme}", url=api_url)

    host = parsed.hostname
    if not host:
        raise AkbuzatTransportError(f"Invalid WebSocket URL: {api_url}", url=api_url)
    port = parsed.port or default_port
    path = parsed.path or "/"
    if parsed.query:
        path = f"{path}?{parsed.query}"
    host_header = host if port == default_port else f"{host}:{port}"
    return use_tls, host, port, path, host_header


def _build_handshake(host_header: str, path: str, token: str) -> tuple[bytes, str]:
    key = base64.b64encode(os.urandom(16)).decode("ascii")
    expected_accept = base64.b64encode(
        hashlib.sha1((key + _WS_GUID).encode("ascii")).digest()
    ).decode("ascii")
    request = (
        f"GET {path} HTTP/1.1\r\n"
        f"Host: {host_header}\r\n"
        f"Upgrade: websocket\r\n"
        f"Connection: Upgrade\r\n"
        f"Sec-WebSocket-Key: {key}\r\n"
        f"Sec-WebSocket-Version: 13\r\n"
        f"Authorization: Bearer {token}\r\n"
        f"\r\n"
    ).encode("ascii")
    return request, expected_accept


def _validate_handshake_response(raw_headers: bytes, expected_accept: str, url: str) -> None:
    lines = raw_headers.decode("latin-1", errors="replace").split("\r\n")
    if not lines or " 101 " not in lines[0]:
        status = lines[0] if lines else "empty response"
        raise AkbuzatTransportError(f"WebSocket upgrade rejected: {status}", url=url)
    headers: dict[str, str] = {}
    for line in lines[1:]:
        if ":" in line:
            k, v = line.split(":", 1)
            headers[k.strip().lower()] = v.strip()
    if headers.get("sec-websocket-accept") != expected_accept:
        raise AkbuzatTransportError("Invalid Sec-WebSocket-Accept header", url=url)


def _encode_client_frame(opcode: int, payload: bytes) -> bytes:
    mask = os.urandom(4)
    length = len(payload)
    header = bytearray([0x80 | (opcode & 0x0F)])
    if length < 126:
        header.append(0x80 | length)
    elif length < 65536:
        header.append(0x80 | 126)
        header.extend(struct.pack("!H", length))
    else:
        header.append(0x80 | 127)
        header.extend(struct.pack("!Q", length))
    header.extend(mask)
    masked = bytes(b ^ mask[i % 4] for i, b in enumerate(payload))
    return bytes(header) + masked


class SyncWebSocket:
    """Blocking RFC 6455 WebSocket connection over stdlib socket/ssl."""

    def __init__(
        self,
        api_url: str,
        token: str,
        *,
        timeout: float = 30.0,
        ssl_context: ssl.SSLContext | None = None,
    ) -> None:
        self._url = api_url
        use_tls, host, port, path, host_header = _ws_endpoint(api_url)
        try:
            raw_sock = socket.create_connection((host, port), timeout=timeout)
            if use_tls:
                ctx = ssl_context or ssl.create_default_context()
                sock: socket.socket = ctx.wrap_socket(raw_sock, server_hostname=host)
            else:
                sock = raw_sock
            sock.settimeout(timeout)
        except OSError as exc:
            raise AkbuzatTransportError(f"WebSocket connection failed: {exc}", url=api_url) from exc

        self._sock = sock
        self._buf = bytearray()
        self._closed = False

        handshake, expected_accept = _build_handshake(host_header, path, token)
        try:
            self._sock.sendall(handshake)
            raw_headers = self._read_until(b"\r\n\r\n")
            _validate_handshake_response(raw_headers, expected_accept, api_url)
            self._sock.settimeout(None)
        except Exception:
            self.close()
            raise

    def _read_exact(self, n: int) -> bytes:
        while len(self._buf) < n:
            chunk = self._sock.recv(max(4096, n - len(self._buf)))
            if not chunk:
                raise EOFError("WebSocket stream closed")
            self._buf.extend(chunk)
        data = bytes(self._buf[:n])
        del self._buf[:n]
        return data

    def _read_until(self, delimiter: bytes, max_bytes: int = 65536) -> bytes:
        while True:
            idx = self._buf.find(delimiter)
            if idx != -1:
                data = bytes(self._buf[:idx])
                del self._buf[: idx + len(delimiter)]
                return data
            if len(self._buf) > max_bytes:
                raise AkbuzatTransportError("WebSocket handshake response too large", url=self._url)
            chunk = self._sock.recv(4096)
            if not chunk:
                raise AkbuzatTransportError("WebSocket closed during handshake", url=self._url)
            self._buf.extend(chunk)

    def send_text(self, text: str) -> None:
        if self._closed:
            raise AkbuzatTransportError("WebSocket is closed", url=self._url)
        try:
            self._sock.sendall(_encode_client_frame(0x1, text.encode("utf-8")))
        except OSError as exc:
            raise AkbuzatTransportError(f"WebSocket send failed: {exc}", url=self._url) from exc

    def recv_text(self) -> str | None:
        """Receives the next complete text message, or returns None on clean close."""
        fragments: list[bytes] = []
        while not self._closed:
            try:
                head = self._read_exact(2)
            except (EOFError, OSError):
                return None

            fin = (head[0] & 0x80) != 0
            opcode = head[0] & 0x0F
            masked = (head[1] & 0x80) != 0
            length = head[1] & 0x7F
            try:
                if length == 126:
                    length = struct.unpack("!H", self._read_exact(2))[0]
                elif length == 127:
                    length = struct.unpack("!Q", self._read_exact(8))[0]
                mask = self._read_exact(4) if masked else None
                payload = self._read_exact(length)
            except (EOFError, OSError):
                return None

            if mask is not None:
                payload = bytes(b ^ mask[i % 4] for i, b in enumerate(payload))

            if opcode == 0x8:  # Close
                self.close()
                return None
            if opcode == 0x9:  # Ping
                try:
                    self._sock.sendall(_encode_client_frame(0xA, payload))
                except OSError:
                    return None
                continue
            if opcode == 0xA:  # Pong
                continue
            if opcode in (0x1, 0x0):
                fragments.append(payload)
                if fin:
                    return b"".join(fragments).decode("utf-8")
        return None

    def close(self) -> None:
        if self._closed:
            return
        self._closed = True
        try:
            self._sock.sendall(_encode_client_frame(0x8, b""))
        except OSError:
            pass
        try:
            self._sock.shutdown(socket.SHUT_RDWR)
        except OSError:
            pass
        try:
            self._sock.close()
        except OSError:
            pass


class AsyncWebSocket:
    """Asyncio RFC 6455 WebSocket connection over stdlib streams."""

    def __init__(
        self,
        url: str,
        reader: asyncio.StreamReader,
        writer: asyncio.StreamWriter,
    ) -> None:
        self._url = url
        self._reader = reader
        self._writer = writer
        self._closed = False

    @classmethod
    async def connect(
        cls,
        api_url: str,
        token: str,
        *,
        timeout: float = 30.0,
        ssl_context: ssl.SSLContext | None = None,
    ) -> AsyncWebSocket:
        use_tls, host, port, path, host_header = _ws_endpoint(api_url)
        ctx = (ssl_context or ssl.create_default_context()) if use_tls else None
        try:
            reader, writer = await asyncio.wait_for(
                asyncio.open_connection(host, port, ssl=ctx, server_hostname=host if use_tls else None),
                timeout=timeout,
            )
        except (OSError, asyncio.TimeoutError) as exc:
            raise AkbuzatTransportError(f"WebSocket connection failed: {exc}", url=api_url) from exc

        ws = cls(api_url, reader, writer)
        handshake, expected_accept = _build_handshake(host_header, path, token)
        try:
            writer.write(handshake)
            await asyncio.wait_for(writer.drain(), timeout=timeout)
            raw_headers = await asyncio.wait_for(reader.readuntil(b"\r\n\r\n"), timeout=timeout)
            _validate_handshake_response(raw_headers[:-4], expected_accept, api_url)
            return ws
        except Exception:
            await ws.close()
            raise

    async def send_text(self, text: str) -> None:
        if self._closed:
            raise AkbuzatTransportError("WebSocket is closed", url=self._url)
        try:
            self._writer.write(_encode_client_frame(0x1, text.encode("utf-8")))
            await self._writer.drain()
        except OSError as exc:
            raise AkbuzatTransportError(f"WebSocket send failed: {exc}", url=self._url) from exc

    async def recv_text(self) -> str | None:
        fragments: list[bytes] = []
        while not self._closed:
            try:
                head = await self._reader.readexactly(2)
            except (asyncio.IncompleteReadError, OSError):
                return None

            fin = (head[0] & 0x80) != 0
            opcode = head[0] & 0x0F
            masked = (head[1] & 0x80) != 0
            length = head[1] & 0x7F
            try:
                if length == 126:
                    length = struct.unpack("!H", await self._reader.readexactly(2))[0]
                elif length == 127:
                    length = struct.unpack("!Q", await self._reader.readexactly(8))[0]
                mask = await self._reader.readexactly(4) if masked else None
                payload = await self._reader.readexactly(length)
            except (asyncio.IncompleteReadError, OSError):
                return None

            if mask is not None:
                payload = bytes(b ^ mask[i % 4] for i, b in enumerate(payload))

            if opcode == 0x8:
                await self.close()
                return None
            if opcode == 0x9:
                try:
                    self._writer.write(_encode_client_frame(0xA, payload))
                    await self._writer.drain()
                except OSError:
                    return None
                continue
            if opcode == 0xA:
                continue
            if opcode in (0x1, 0x0):
                fragments.append(payload)
                if fin:
                    return b"".join(fragments).decode("utf-8")
        return None

    async def close(self) -> None:
        if self._closed:
            return
        self._closed = True
        try:
            self._writer.write(_encode_client_frame(0x8, b""))
            await self._writer.drain()
        except OSError:
            pass
        try:
            self._writer.close()
            await self._writer.wait_closed()
        except OSError:
            pass
