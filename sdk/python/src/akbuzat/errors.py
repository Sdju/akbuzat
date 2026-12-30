"""Structured error hierarchy and JSON-RPC 2.0 error codes for Akbuzat API v1."""

from __future__ import annotations

from enum import IntEnum


class RpcErrorCode(IntEnum):
    PARSE_ERROR = -32700
    INVALID_REQUEST = -32600
    METHOD_NOT_FOUND = -32601
    INVALID_PARAMS = -32602
    INTERNAL_ERROR = -32603

    PERMISSION_DENIED = -32001
    START_FAILED = -32002
    NOT_FOUND = -32004
    LEASE_LIMIT = -32005
    STREAM_REQUIRED = -32006
    SERVICE_TIMEOUT = -32008
    OPERATION_CANCELLED = -32009
    SERVICE_FAILED = -32010
    DUPLICATE_OPERATION = -32011
    QR_TOO_LARGE = -32012
    CONFIG_INVALID = -32013
    RELOAD_FAILED = -32014
    NOTIFICATIONS_UNAVAILABLE = -32015
    NOTIFICATION_LIMIT = -32016
    SECRETS_UNAVAILABLE = -32017
    DESKTOP_UNAVAILABLE = -32018
    DESKTOP_CONFLICT = -32019
    PERMISSION_REQUEST_LIMIT = -32020
    STORAGE_UNAVAILABLE = -32021
    DIALOGS_UNAVAILABLE = -32022
    DIALOG_BUSY = -32023
    SHELL_UNAVAILABLE = -32024
    LAUNCH_UNAVAILABLE = -32025
    PROTOCOL_CONFLICT = -32026
    WINDOWS_UNAVAILABLE = -32027
    POWER_UNAVAILABLE = -32028


class AkbuzatError(Exception):
    """Base exception for all Akbuzat SDK errors."""


class AkbuzatConfigError(AkbuzatError):
    """Raised when Akbuzat credentials or configuration are missing or invalid."""


class AkbuzatTransportError(AkbuzatError):
    """Raised on HTTP, socket, or WebSocket transport failures."""

    def __init__(
        self,
        message: str,
        *,
        status: int | None = None,
        url: str | None = None,
    ) -> None:
        super().__init__(message)
        self.status = status
        self.url = url


class AkbuzatRpcError(AkbuzatError):
    """Raised when the Akbuzat daemon returns a JSON-RPC error object."""

    def __init__(
        self,
        code: int,
        message: str,
        *,
        method: str | None = None,
    ) -> None:
        super().__init__(message)
        self.code = code
        self.rpc_message = message
        self.method = method

    @property
    def is_permission_denied(self) -> bool:
        return self.code == RpcErrorCode.PERMISSION_DENIED

    @property
    def is_not_found(self) -> bool:
        return self.code == RpcErrorCode.NOT_FOUND

    @property
    def is_method_not_found(self) -> bool:
        return self.code == RpcErrorCode.METHOD_NOT_FOUND

    @property
    def is_invalid_params(self) -> bool:
        return self.code == RpcErrorCode.INVALID_PARAMS

    @property
    def is_timeout(self) -> bool:
        return self.code == RpcErrorCode.SERVICE_TIMEOUT

    @property
    def is_cancelled(self) -> bool:
        return self.code == RpcErrorCode.OPERATION_CANCELLED

    @property
    def is_lease_limit(self) -> bool:
        return self.code == RpcErrorCode.LEASE_LIMIT

    @property
    def is_config_invalid(self) -> bool:
        return self.code == RpcErrorCode.CONFIG_INVALID
