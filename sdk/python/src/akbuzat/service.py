"""Helpers for implementing Akbuzat HTTP (ASGI/WSGI/raw) and STDIO service providers."""

from __future__ import annotations

import hmac
import inspect
import json
import os
import sys
from collections.abc import Callable, Mapping
from typing import Any, TextIO

from .errors import AkbuzatRpcError, RpcErrorCode

DEFAULT_MAX_BODY_BYTES = 1024 * 1024


def verify_service_token(
    authorization_header: str | None,
    expected_token: str | None = None,
    *,
    env: Mapping[str, str] | None = None,
) -> bool:
    """Constant-time verification of `Authorization: Bearer <AKBUZAT_SERVICE_TOKEN>`."""
    expected = expected_token
    if expected is None:
        source = os.environ if env is None else env
        expected = source.get("AKBUZAT_SERVICE_TOKEN")
    if not expected or not authorization_header:
        return False
    if not authorization_header.startswith("Bearer "):
        return False
    provided = authorization_header[len("Bearer ") :]
    return hmac.compare_digest(provided.encode("utf-8"), expected.encode("utf-8"))


class ServiceRouter:
    """JSON-RPC 2.0 router for Akbuzat HTTP and STDIO service providers.

    Example:
        router = ServiceRouter()

        @router.method("identity")
        def identity(params):
            return {"ok": True, **params}

        # FastAPI / Starlette / Uvicorn:
        app.mount("/rpc", router.asgi_app())

        # Flask / WSGI:
        # router.wsgi_app()
    """

    def __init__(
        self,
        methods: Mapping[str, Callable[..., Any]] | None = None,
        *,
        service_token: str | None = None,
        env: Mapping[str, str] | None = None,
        max_body_bytes: int = DEFAULT_MAX_BODY_BYTES,
        allow_unauthenticated: bool = False,
    ) -> None:
        self._methods: dict[str, Callable[..., Any]] = dict(methods or {})
        self._service_token = service_token
        self._env = env
        self.max_body_bytes = max_body_bytes
        self.allow_unauthenticated = allow_unauthenticated

    def method(self, name: str) -> Callable[[Callable[..., Any]], Callable[..., Any]]:
        """Decorator to register a JSON-RPC service method handler."""

        def decorator(fn: Callable[..., Any]) -> Callable[..., Any]:
            self._methods[name] = fn
            return fn

        return decorator

    def register(self, name: str, fn: Callable[..., Any]) -> None:
        self._methods[name] = fn

    def check_auth(self, authorization_header: str | None) -> bool:
        if self.allow_unauthenticated:
            return True
        return verify_service_token(
            authorization_header,
            self._service_token,
            env=self._env,
        )

    def _parse_request(
        self, raw_body: str | bytes
    ) -> tuple[int, dict[str, Any] | None, Any, str | None, dict[str, Any] | None]:
        try:
            text = raw_body.decode("utf-8") if isinstance(raw_body, bytes) else raw_body
            payload = json.loads(text)
        except (UnicodeDecodeError, json.JSONDecodeError):
            return (
                400,
                {
                    "jsonrpc": "2.0",
                    "id": None,
                    "error": {"code": int(RpcErrorCode.PARSE_ERROR), "message": "parse error"},
                },
                None,
                None,
                None,
            )

        if not isinstance(payload, dict):
            return (
                400,
                {
                    "jsonrpc": "2.0",
                    "id": None,
                    "error": {
                        "code": int(RpcErrorCode.INVALID_REQUEST),
                        "message": "invalid request",
                    },
                },
                None,
                None,
                None,
            )

        req_id = payload.get("id")
        if req_id is not None and not isinstance(req_id, (int, str)):
            req_id = None

        method = payload.get("method")
        if payload.get("jsonrpc") != "2.0" or not isinstance(method, str):
            return (
                400,
                {
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "error": {
                        "code": int(RpcErrorCode.INVALID_REQUEST),
                        "message": "invalid request",
                    },
                },
                req_id,
                None,
                None,
            )

        if method not in self._methods:
            return (
                200,
                {
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "error": {
                        "code": int(RpcErrorCode.METHOD_NOT_FOUND),
                        "message": "method not found",
                    },
                },
                req_id,
                method,
                None,
            )

        params = payload.get("params", {})
        if not isinstance(params, dict):
            return (
                200,
                {
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "error": {
                        "code": int(RpcErrorCode.INVALID_PARAMS),
                        "message": "invalid params",
                    },
                },
                req_id,
                method,
                None,
            )

        return 200, None, req_id, method, params

    def dispatch_sync(self, raw_body: str | bytes) -> tuple[int, dict[str, Any]]:
        status, err_resp, req_id, method, params = self._parse_request(raw_body)
        if err_resp is not None:
            return status, err_resp
        assert method is not None and params is not None
        handler = self._methods[method]
        try:
            result = handler(params)
            if inspect.isawaitable(result):
                raise RuntimeError(
                    f"Async handler '{method}' cannot run in sync dispatch; use dispatch_async()"
                )
            return 200, {"jsonrpc": "2.0", "id": req_id, "result": result}
        except AkbuzatRpcError as exc:
            return 200, {
                "jsonrpc": "2.0",
                "id": req_id,
                "error": {"code": int(exc.code), "message": exc.rpc_message},
            }
        except Exception as exc:
            return 200, {
                "jsonrpc": "2.0",
                "id": req_id,
                "error": {
                    "code": int(RpcErrorCode.SERVICE_FAILED),
                    "message": str(exc) or "service failed",
                },
            }

    async def dispatch_async(self, raw_body: str | bytes) -> tuple[int, dict[str, Any]]:
        status, err_resp, req_id, method, params = self._parse_request(raw_body)
        if err_resp is not None:
            return status, err_resp
        assert method is not None and params is not None
        handler = self._methods[method]
        try:
            result = handler(params)
            if inspect.isawaitable(result):
                result = await result
            return 200, {"jsonrpc": "2.0", "id": req_id, "result": result}
        except AkbuzatRpcError as exc:
            return 200, {
                "jsonrpc": "2.0",
                "id": req_id,
                "error": {"code": int(exc.code), "message": exc.rpc_message},
            }
        except Exception as exc:
            return 200, {
                "jsonrpc": "2.0",
                "id": req_id,
                "error": {
                    "code": int(RpcErrorCode.SERVICE_FAILED),
                    "message": str(exc) or "service failed",
                },
            }

    def handle_http_sync(
        self,
        *,
        method: str,
        authorization: str | None,
        body: bytes,
    ) -> tuple[int, dict[str, str], bytes]:
        if method.upper() != "POST":
            return 405, {}, b""
        if not self.check_auth(authorization):
            return 403, {}, b""
        if len(body) > self.max_body_bytes:
            return 413, {}, b""
        status, response = self.dispatch_sync(body)
        payload = json.dumps(response).encode("utf-8")
        return (
            status,
            {
                "Content-Type": "application/json; charset=utf-8",
                "Cache-Control": "no-store",
            },
            payload,
        )

    def wsgi_app(self) -> Callable[[dict[str, Any], Callable[..., Any]], list[bytes]]:
        """Returns a PEP 3333 WSGI callable for Flask, Django, Gunicorn, etc."""

        def app(environ: dict[str, Any], start_response: Callable[..., Any]) -> list[bytes]:
            http_method = environ.get("REQUEST_METHOD", "GET")
            auth = environ.get("HTTP_AUTHORIZATION")
            if http_method.upper() != "POST":
                start_response("405 Method Not Allowed", [("Content-Length", "0")])
                return [b""]
            if not self.check_auth(auth):
                start_response("403 Forbidden", [("Content-Length", "0")])
                return [b""]

            stream = environ.get("wsgi.input")
            body = stream.read(self.max_body_bytes + 1) if stream is not None else b""
            if len(body) > self.max_body_bytes:
                start_response("413 Payload Too Large", [("Content-Length", "0")])
                return [b""]

            status, headers, payload = self.handle_http_sync(
                method=http_method,
                authorization=auth,
                body=body,
            )
            reason = {200: "OK", 400: "Bad Request"}.get(status, "Error")
            header_list = list(headers.items()) + [("Content-Length", str(len(payload)))]
            start_response(f"{status} {reason}", header_list)
            return [payload]

        return app

    def asgi_app(self) -> Callable[[dict[str, Any], Callable[..., Any], Callable[..., Any]], Any]:
        """Returns an ASGI 3.0 callable for FastAPI, Starlette, Litestar, Uvicorn, etc."""

        async def app(
            scope: dict[str, Any],
            receive: Callable[..., Any],
            send: Callable[..., Any],
        ) -> None:
            if scope.get("type") != "http":
                return

            async def send_simple(status: int, body: bytes = b"", headers: list[tuple[bytes, bytes]] | None = None) -> None:
                await send(
                    {
                        "type": "http.response.start",
                        "status": status,
                        "headers": headers or [],
                    }
                )
                await send({"type": "http.response.body", "body": body})

            if str(scope.get("method", "GET")).upper() != "POST":
                await send_simple(405)
                return

            auth: str | None = None
            for k, v in scope.get("headers", ()):
                if k.lower() == b"authorization":
                    auth = v.decode("latin-1")
                    break

            if not self.check_auth(auth):
                await send_simple(403)
                return

            chunks: list[bytes] = []
            total = 0
            while True:
                msg = await receive()
                part = msg.get("body", b"")
                total += len(part)
                if total > self.max_body_bytes:
                    await send_simple(413)
                    return
                chunks.append(part)
                if not msg.get("more_body", False):
                    break

            status, response = await self.dispatch_async(b"".join(chunks))
            payload = json.dumps(response).encode("utf-8")
            await send_simple(
                status,
                payload,
                [
                    (b"content-type", b"application/json; charset=utf-8"),
                    (b"cache-control", b"no-store"),
                ],
            )

        return app


def run_stdio_service(
    methods: Mapping[str, Callable[..., Any]] | ServiceRouter,
    *,
    stdin: TextIO | None = None,
    stdout: TextIO | None = None,
    max_body_bytes: int = DEFAULT_MAX_BODY_BYTES,
) -> dict[str, Any]:
    """Executes a single-invocation Akbuzat STDIO service provider."""
    router = methods if isinstance(methods, ServiceRouter) else ServiceRouter(methods, max_body_bytes=max_body_bytes)
    in_stream = sys.stdin if stdin is None else stdin
    out_stream = sys.stdout if stdout is None else stdout

    raw = in_stream.read(max_body_bytes + 1)
    if len(raw.encode("utf-8")) > max_body_bytes:
        response: dict[str, Any] = {
            "jsonrpc": "2.0",
            "id": None,
            "error": {"code": int(RpcErrorCode.INVALID_REQUEST), "message": "request too large"},
        }
    else:
        _, response = router.dispatch_sync(raw.strip())

    out_stream.write(json.dumps(response) + "\n")
    out_stream.flush()
    return response
