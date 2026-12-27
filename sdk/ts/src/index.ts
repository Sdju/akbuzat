// Backend only. Never bundle a process or operator credential into browser code.

export { AkbuzatClient, akbuzat, connectOptional, createClient } from './client.ts'
export {
  isRunningInAkbuzat,
  parseAppEndpoint,
  readAkbuzatEnv,
  resolveCredentials,
  type AppEndpoint,
  type ResolvedCredentials,
} from './env.ts'
export {
  AkbuzatConfigError,
  AkbuzatError,
  AkbuzatRpcError,
  AkbuzatTransportError,
  RpcErrorCode,
  isAkbuzatRpcError,
  type RpcErrorCodeValue,
} from './errors.ts'
export type { Lease } from './lifecycle.ts'
export {
  createServiceHandler,
  dispatchServiceRequest,
  isHealthCheckPath,
  runStdioService,
  verifyServiceToken,
  writeHealthResponse,
  type HttpServiceHandler,
  type JsonRpcServiceResponse,
  type ServiceCallContext,
  type ServiceHandlerOptions,
  type ServiceMethodHandler,
  type ServiceMethodMap,
} from './service.ts'
export {
  trayActions,
  trayIconFromPngBuffer,
  trayIconFromPngFile,
  trayIconName,
  trayItem,
  traySeparator,
} from './tray.ts'
export type { RpcCallOptions } from './transport.ts'
export type * from './types.ts'
