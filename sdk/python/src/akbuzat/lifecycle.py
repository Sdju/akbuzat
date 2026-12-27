"""Lifecycle lease handles with automatic background renewal for sync and async clients."""

from __future__ import annotations

import asyncio
import threading
from collections.abc import Awaitable, Callable
from typing import Any

from .types import LeaseGrant

SyncRpcFn = Callable[[str, dict[str, Any]], Any]
AsyncRpcFn = Callable[[str, dict[str, Any]], Awaitable[Any]]


class Lease:
    """Synchronous lifecycle lease with automatic renewal every `ttl / 3` seconds.

    Use as a context manager:
        with client.lifecycle.hold("Build", ttl=60) as lease:
            ...
    """

    def __init__(
        self,
        rpc: SyncRpcFn,
        lease_id: str,
        ttl: int,
        reason: str,
        *,
        app: str | None = None,
        on_renew_error: Callable[[Exception], None] | None = None,
    ) -> None:
        self._rpc = rpc
        self.id = lease_id
        self.ttl = ttl
        self.reason = reason
        self.app = app
        self._on_renew_error = on_renew_error
        self._released = False
        self._lock = threading.Lock()
        self._stop = threading.Event()
        self._lost = threading.Event()
        self._last_error: Exception | None = None

        self._thread = threading.Thread(
            target=self._renew_loop,
            name=f"akbuzat-lease-{lease_id[:8]}",
            daemon=True,
        )
        self._thread.start()

    @property
    def released(self) -> bool:
        return self._released

    @property
    def lost(self) -> bool:
        """True if automatic renewal failed and the lease may have expired."""
        return self._lost.is_set()

    @property
    def last_error(self) -> Exception | None:
        return self._last_error

    def _lease_params(self) -> dict[str, Any]:
        params: dict[str, Any] = {"id": self.id}
        if self.app is not None:
            params["app"] = self.app
        return params

    def _renew_loop(self) -> None:
        interval = max(0.1, self.ttl * 0.333)
        while not self._stop.wait(interval):
            if self._released:
                return
            try:
                self._rpc("lifecycle.renew", self._lease_params())
            except Exception as exc:
                if not self._released:
                    self._last_error = exc
                    self._lost.set()
                    if self._on_renew_error is not None:
                        self._on_renew_error(exc)
                return

    def renew(self) -> LeaseGrant:
        return self._rpc("lifecycle.renew", self._lease_params())

    def release(self) -> None:
        with self._lock:
            if self._released:
                return
            self._released = True
            self._stop.set()
        self._rpc("lifecycle.release", self._lease_params())

    def __enter__(self) -> Lease:
        return self

    def __exit__(self, _exc_type: Any, _exc: Any, _tb: Any) -> None:
        self.release()


class AsyncLease:
    """Asynchronous lifecycle lease with automatic renewal every `ttl / 3` seconds.

    Use as an async context manager:
        async with await client.lifecycle.hold("Build", ttl=60) as lease:
            ...
    """

    def __init__(
        self,
        rpc: AsyncRpcFn,
        lease_id: str,
        ttl: int,
        reason: str,
        *,
        app: str | None = None,
        on_renew_error: Callable[[Exception], None] | None = None,
    ) -> None:
        self._rpc = rpc
        self.id = lease_id
        self.ttl = ttl
        self.reason = reason
        self.app = app
        self._on_renew_error = on_renew_error
        self._released = False
        self._lost = asyncio.Event()
        self._last_error: Exception | None = None
        self._task = asyncio.create_task(self._renew_loop())

    @property
    def released(self) -> bool:
        return self._released

    @property
    def lost(self) -> bool:
        return self._lost.is_set()

    @property
    def last_error(self) -> Exception | None:
        return self._last_error

    def _lease_params(self) -> dict[str, Any]:
        params: dict[str, Any] = {"id": self.id}
        if self.app is not None:
            params["app"] = self.app
        return params

    async def _renew_loop(self) -> None:
        interval = max(0.1, self.ttl * 0.333)
        try:
            while not self._released:
                await asyncio.sleep(interval)
                if self._released:
                    return
                await self._rpc("lifecycle.renew", self._lease_params())
        except asyncio.CancelledError:
            return
        except Exception as exc:
            if not self._released:
                self._last_error = exc
                self._lost.set()
                if self._on_renew_error is not None:
                    self._on_renew_error(exc)

    async def renew(self) -> LeaseGrant:
        return await self._rpc("lifecycle.renew", self._lease_params())

    async def release(self) -> None:
        if self._released:
            return
        self._released = True
        self._task.cancel()
        try:
            await self._task
        except asyncio.CancelledError:
            pass
        await self._rpc("lifecycle.release", self._lease_params())

    async def __aenter__(self) -> AsyncLease:
        return self

    async def __aexit__(self, _exc_type: Any, _exc: Any, _tb: Any) -> None:
        await self.release()
