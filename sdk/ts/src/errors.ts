/**
 * Structured error hierarchy and JSON-RPC 2.0 error codes for Akbuzat API v1.
 */

export const RpcErrorCode = {
  PARSE_ERROR: -32700,
  INVALID_REQUEST: -32600,
  METHOD_NOT_FOUND: -32601,
  INVALID_PARAMS: -32602,
  INTERNAL_ERROR: -32603,

  PERMISSION_DENIED: -32001,
  START_FAILED: -32002,
  NOT_FOUND: -32004,
  LEASE_LIMIT: -32005,
  STREAM_REQUIRED: -32006,
  SERVICE_TIMEOUT: -32008,
  OPERATION_CANCELLED: -32009,
  SERVICE_FAILED: -32010,
  DUPLICATE_OPERATION: -32011,
  QR_TOO_LARGE: -32012,
  CONFIG_INVALID: -32013,
  RELOAD_FAILED: -32014,
  NOTIFICATIONS_UNAVAILABLE: -32015,
  NOTIFICATION_LIMIT: -32016,
  SECRETS_UNAVAILABLE: -32017,
  DESKTOP_UNAVAILABLE: -32018,
  DESKTOP_CONFLICT: -32019,
  PERMISSION_REQUEST_LIMIT: -32020,
  STORAGE_UNAVAILABLE: -32021,
  DIALOGS_UNAVAILABLE: -32022,
  DIALOG_BUSY: -32023,
  SHELL_UNAVAILABLE: -32024,
  LAUNCH_UNAVAILABLE: -32025,
  PROTOCOL_CONFLICT: -32026,
  WINDOWS_UNAVAILABLE: -32027,
  POWER_UNAVAILABLE: -32028,
} as const

export type RpcErrorCodeValue = (typeof RpcErrorCode)[keyof typeof RpcErrorCode] | number

export class AkbuzatError extends Error {
  constructor(message: string, options?: { cause?: unknown }) {
    super(message, options)
    this.name = new.target.name
  }
}

export class AkbuzatConfigError extends AkbuzatError {}

export class AkbuzatTransportError extends AkbuzatError {
  readonly status?: number
  readonly url?: string

  constructor(message: string, options?: { status?: number; url?: string; cause?: unknown }) {
    super(message, { cause: options?.cause })
    this.status = options?.status
    this.url = options?.url
  }
}

export class AkbuzatRpcError extends AkbuzatError {
  readonly code: RpcErrorCodeValue
  readonly rpcMessage: string
  readonly method?: string

  constructor(
    code: RpcErrorCodeValue,
    message: string,
    options?: { method?: string; cause?: unknown }
  ) {
    super(message, { cause: options?.cause })
    this.code = code
    this.rpcMessage = message
    this.method = options?.method
  }

  get isPermissionDenied(): boolean {
    return this.code === RpcErrorCode.PERMISSION_DENIED
  }

  get isNotFound(): boolean {
    return this.code === RpcErrorCode.NOT_FOUND
  }

  get isMethodNotFound(): boolean {
    return this.code === RpcErrorCode.METHOD_NOT_FOUND
  }

  get isInvalidParams(): boolean {
    return this.code === RpcErrorCode.INVALID_PARAMS
  }

  get isTimeout(): boolean {
    return this.code === RpcErrorCode.SERVICE_TIMEOUT
  }

  get isCancelled(): boolean {
    return this.code === RpcErrorCode.OPERATION_CANCELLED
  }

  get isLeaseLimit(): boolean {
    return this.code === RpcErrorCode.LEASE_LIMIT
  }

  get isConfigInvalid(): boolean {
    return this.code === RpcErrorCode.CONFIG_INVALID
  }
}

export function isAkbuzatRpcError(err: unknown, code?: RpcErrorCodeValue): err is AkbuzatRpcError {
  if (!(err instanceof AkbuzatRpcError)) return false
  return code === undefined || err.code === code
}
