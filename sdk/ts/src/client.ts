import { randomUUID } from 'node:crypto'
import { AkbuzatConfigError } from './errors.ts'
import { readAkbuzatEnv, resolveCredentials } from './env.ts'
import { createLease, type Lease } from './lifecycle.ts'
import { RpcTransport, type RpcCallOptions } from './transport.ts'
import type {
  AkbuzatClientOptions,
  AkbuzatEnv,
  ApiMethodDescription,
  ApiSchema,
  AppAddResult,
  AppConfig,
  AppLifecycleEvent,
  AppLogsResponse,
  AppMetrics,
  AppRemoveResult,
  AppStatus,
  DesktopResult,
  AutostartCompletedEvent,
  AutostartRunResult,
  AutostartSetParams,
  AutostartSetResult,
  AutostartStatus,
  AutostartStatusEvent,
  ClientPairParams,
  ClientPairResult,
  ClientQrResult,
  ConfigReloadResult,
  EventMessage,
  HoldOptions,
  LaunchDispatchParams,
  LaunchDispatchResult,
  LaunchInfo,
  LaunchPayload,
  LeaseGrant,
  LeaseInfo,
  PairedClientSummary,
  Params,
  PermissionChangedEvent,
  PermissionQueryResult,
  PermissionRequestResult,
  PowerGrant,
  PowerInhibitOptions,
  PowerLeaseInfo,
  SelfInfo,
  ServiceCallOptions,
  StorageInfo,
  SubscribeOptions,
  Subscription,
  SystemCapabilities,
  SystemInfo,
  NotificationSpec,
  OpenFilesOptions,
  OpenFilesResult,
  PickDirectoryOptions,
  PickDirectoryResult,
  ProtocolRegistration,
  ProtocolStatus,
  SaveFileOptions,
  SaveFileResult,
  ShortcutActionEvent,
  ShortcutCapabilities,
  ShortcutMode,
  ShortcutState,
  TrayActionEvent,
  TrayListResponse,
  UserFolderName,
  AppFolderName,
  TraySpec,
  WindowOpenForOptions,
  WindowOpenOptions,
  WindowOpenResult,
  TrayState,
} from './types.ts'

export class AkbuzatClient implements Disposable {
  readonly apiUrl: string
  readonly appId?: string
  readonly env: AkbuzatEnv
  private readonly transport: RpcTransport

  constructor(options: AkbuzatClientOptions = {}) {
    const creds = resolveCredentials(options)
    this.apiUrl = creds.apiUrl
    this.appId = creds.appId
    this.env = creds.env
    this.transport = new RpcTransport({
      apiUrl: creds.apiUrl,
      token: creds.token,
      timeoutMs: options.timeoutMs,
      autoReconnect: options.autoReconnect,
      reconnectDelayMs: options.reconnectDelayMs,
      fetch: options.fetch,
    })
  }

  /**
   * Creates a client from environment variables (`AKBUZAT_API` + `AKBUZAT_TOKEN` or `AKBUZAT_RUNTIME`).
   */
  static fromEnv(
    env: Record<string, string | undefined> = process.env,
    options: Omit<AkbuzatClientOptions, 'env'> = {}
  ): AkbuzatClient {
    return new AkbuzatClient({ ...options, env })
  }

  /**
   * Creates a client if Akbuzat credentials are available, or returns `null` when running standalone.
   */
  static tryFromEnv(
    env: Record<string, string | undefined> = process.env,
    options: Omit<AkbuzatClientOptions, 'env'> = {}
  ): AkbuzatClient | null {
    const parsed = readAkbuzatEnv(env)
    const hasAppCreds = Boolean(parsed.apiUrl && parsed.token)
    const hasRuntime = Boolean(options.runtimeDir ?? parsed.runtimeDir)
    const hasExplicit = Boolean(options.apiUrl && options.token)
    if (!hasAppCreds && !hasRuntime && !hasExplicit) {
      return null
    }
    try {
      return new AkbuzatClient({ ...options, env })
    } catch (err) {
      if (err instanceof AkbuzatConfigError) return null
      throw err
    }
  }

  /**
   * Creates an operator client from a daemon runtime directory containing `client.json`.
   */
  static fromRuntimeDir(
    runtimeDir: string,
    options: Omit<AkbuzatClientOptions, 'runtimeDir'> = {}
  ): AkbuzatClient {
    return new AkbuzatClient({ ...options, runtimeDir })
  }

  /**
   * Sends a raw JSON-RPC 2.0 request to the Akbuzat daemon.
   */
  rpc = <T = unknown>(
    method: string,
    params: Params = {},
    options?: RpcCallOptions
  ): Promise<T> => {
    return this.transport.rpc<T>(method, params, options)
  }

  /**
   * API introspection methods (`api.*`).
   */
  readonly api = {
    methods: () => this.rpc<string[]>('api.methods'),
    describe: (method: string) => this.rpc<ApiMethodDescription>('api.describe', { method }),
    schema: () => this.rpc<ApiSchema>('api.schema'),
  }

  /**
   * Caller identity and permissions (`self.*`).
   */
  readonly self = {
    get: () => this.rpc<SelfInfo>('self.get'),
  }

  /**
   * Application self-permission queries, dynamic requests, and change events (`permissions.*`).
   */
  readonly permissions = {
    query: (name: string) => this.rpc<PermissionQueryResult>('permissions.query', { name }),
    request: (name: string, options: { reason?: string } = {}) =>
      this.rpc<PermissionRequestResult>(
        'permissions.request',
        options.reason === undefined ? { name } : { name, reason: options.reason }
      ),
    onChange: async (
      handler: (event: PermissionChangedEvent) => void | Promise<void>,
      options: SubscribeOptions = {}
    ): Promise<Subscription> => {
      const targetApp = this.appId ?? (await this.self.get()).app
      if (!targetApp) {
        throw new AkbuzatConfigError('Missing AKBUZAT_APP_ID for permissions.onChange')
      }
      return this.events.subscribe<PermissionChangedEvent>(
        `permissions.changed.${targetApp}`,
        (msg) => handler(msg.data),
        options
      )
    },
  }

  /**
   * Application lifecycle, logs, and dynamic registration (`apps.*`).
   */
  readonly desktop = {
    install: (id: string) => this.rpc<DesktopResult>('desktop.install', { id }),
    uninstall: (id: string) => this.rpc<DesktopResult>('desktop.uninstall', { id }),
  }

  /**
   * Application window opening (`windows.*`).
   */
  readonly windows = {
    open: (options: WindowOpenForOptions = {}) =>
      this.rpc<WindowOpenResult>('windows.open', options as unknown as Params),
  }

  readonly apps = {
    open: (id: string, options: WindowOpenOptions = {}) =>
      this.rpc<WindowOpenResult>('apps.open', { id, ...options }),
    list: () => this.rpc<string[]>('apps.list'),
    get: (id: string) => this.rpc<AppStatus>('apps.get', { id }),
    start: (id: string) => this.rpc<AppStatus>('apps.start', { id }),
    stop: (id: string) => this.rpc<AppStatus>('apps.stop', { id }),
    logs: (id: string, tail?: number) =>
      this.rpc<AppLogsResponse>('apps.logs', tail === undefined ? { id } : { id, tail }),
    metrics: (id: string) => this.rpc<AppMetrics>('apps.metrics', { id }),
    add: (config: AppConfig, persist = true) =>
      this.rpc<AppAddResult>('apps.add', { config, persist }),
    remove: (id: string, persist = true) =>
      this.rpc<AppRemoveResult>('apps.remove', { id, persist }),
  }

  /**
   * Configuration hot-reload (`config.*`).
   */
  readonly config = {
    reload: () => this.rpc<ConfigReloadResult>('config.reload'),
  }

  /**
   * Autostart orchestration and restart policies (`autostart.*`).
   */
  readonly autostart = {
    status: () => this.rpc<AutostartStatus>('autostart.status'),
    run: (force = true) => this.rpc<AutostartRunResult>('autostart.run', { force }),
    set: (params: AutostartSetParams) =>
      this.rpc<AutostartSetResult>('autostart.set', params as unknown as Params),
    wait: async (options: { timeoutMs?: number; pollIntervalMs?: number; signal?: AbortSignal } = {}) => {
      const timeoutMs = options.timeoutMs ?? 60_000
      const pollIntervalMs = options.pollIntervalMs ?? 250
      const deadline = Date.now() + timeoutMs
      while (true) {
        if (options.signal?.aborted) {
          throw options.signal.reason ?? new Error('autostart.wait aborted')
        }
        const status = await this.autostart.status()
        if (!status.running) return status
        if (Date.now() >= deadline) {
          throw new Error(`Timed out waiting for autostart run #${status.runId} after ${timeoutMs}ms`)
        }
        await sleep(Math.min(pollIntervalMs, Math.max(10, deadline - Date.now())), options.signal)
      }
    },
  }

  /**
   * Process lifecycle leases (`lifecycle.*`).
   */
  readonly lifecycle = {
    list: (app?: string) =>
      this.rpc<LeaseInfo[]>('lifecycle.list', app === undefined ? {} : { app }),
    hold: (reason: string, ttlOrOptions?: number | HoldOptions): Promise<Lease> => {
      const options: HoldOptions =
        typeof ttlOrOptions === 'number' ? { ttl: ttlOrOptions } : (ttlOrOptions ?? {})
      return createLease(this.transport, reason, options)
    },
    renew: (id: string, app?: string) =>
      this.rpc<LeaseGrant>('lifecycle.renew', app === undefined ? { id } : { id, app }),
    release: (id: string, app?: string) =>
      this.rpc<boolean>('lifecycle.release', app === undefined ? { id } : { id, app }),
    /**
     * Acquires a lease for the duration of `fn`, automatically renewing it and releasing it in `finally`.
     */
    withHold: async <T>(
      reason: string,
      fn: (lease: Lease) => Promise<T> | T,
      ttlOrOptions?: number | HoldOptions
    ): Promise<T> => {
      const lease = await this.lifecycle.hold(reason, ttlOrOptions)
      try {
        return await fn(lease)
      } finally {
        await lease.release()
      }
    },
  }

  /**
   * System sleep inhibition (`power.*`).
   */
  readonly power = {
    list: (app?: string) =>
      this.rpc<PowerLeaseInfo[]>('power.list', app === undefined ? {} : { app }),
    inhibit: (reason: string, ttlOrOptions?: number | PowerInhibitOptions) => {
      const opts: PowerInhibitOptions =
        typeof ttlOrOptions === 'number' ? { ttl: ttlOrOptions } : (ttlOrOptions ?? {})
      const params: Params = { reason }
      if (opts.ttl !== undefined) params.ttl = opts.ttl
      if (opts.app !== undefined) params.app = opts.app
      return this.rpc<PowerGrant>('power.inhibit', params)
    },
    renew: (id: string, app?: string) =>
      this.rpc<PowerGrant>('power.renew', app === undefined ? { id } : { id, app }),
    release: (id: string, app?: string) =>
      this.rpc<boolean>('power.release', app === undefined ? { id } : { id, app }),
  }

  /**
   * Inter-app JSON-RPC services (`services.*`).
   */
  readonly services = {
    list: () => this.rpc<string[]>('services.list'),
    call: async <T = unknown>(
      method: string,
      params: Params = {},
      operationOrOptions?: string | ServiceCallOptions
    ): Promise<T> => {
      const opts: ServiceCallOptions =
        typeof operationOrOptions === 'string'
          ? { operation: operationOrOptions }
          : (operationOrOptions ?? {})

      const operation = opts.operation ?? (opts.signal ? `op-${randomUUID()}` : undefined)
      const rpcParams: Params = { method, params }
      if (operation !== undefined) rpcParams.operation = operation

      let onAbort: (() => void) | undefined
      if (opts.signal && operation) {
        onAbort = () => {
          void this.services.cancel(operation).catch(() => {})
        }
        if (opts.signal.aborted) {
          onAbort()
        } else {
          opts.signal.addEventListener('abort', onAbort, { once: true })
        }
      }

      try {
        return await this.rpc<T>('services.call', rpcParams, {
          timeoutMs: opts.timeoutMs,
          signal: opts.signal,
        })
      } finally {
        if (opts.signal && onAbort) {
          opts.signal.removeEventListener('abort', onAbort)
        }
      }
    },
    cancel: (id: string) => this.rpc<boolean>('services.cancel', { id }),
  }

  /**
   * Pub/sub events over multiplexed WebSocket (`events.*`).
   */
  readonly events = {
    emit: (topic: string, data?: unknown) =>
      this.rpc<boolean>('events.emit', data === undefined ? { topic } : { topic, data }),
    subscribe: <T = unknown>(
      topic: string,
      handler: (event: EventMessage<T>) => void,
      onErrorOrOptions?: ((err: unknown) => void) | SubscribeOptions
    ): Promise<Subscription> => {
      const options: SubscribeOptions =
        typeof onErrorOrOptions === 'function'
          ? { onError: onErrorOrOptions }
          : (onErrorOrOptions ?? {})
      return this.transport.subscribe<T>(topic, handler, options)
    },
    stream: <T = unknown>(topic: string, options?: { signal?: AbortSignal }) =>
      this.transport.stream<T>(topic, options),
    onAppLifecycle: (
      handler: (event: EventMessage<AppLifecycleEvent>) => void,
      options?: SubscribeOptions
    ) => this.events.subscribe<AppLifecycleEvent>('apps.lifecycle', handler, options),
    onAutostartStatus: (
      handler: (event: EventMessage<AutostartStatusEvent>) => void,
      options?: SubscribeOptions
    ) => this.events.subscribe<AutostartStatusEvent>('autostart.status', handler, options),
    onAutostartCompleted: (
      handler: (event: EventMessage<AutostartCompletedEvent>) => void,
      options?: SubscribeOptions
    ) => this.events.subscribe<AutostartCompletedEvent>('autostart.completed', handler, options),
  }

  readonly secrets = {
    available: () => this.rpc<boolean>('secrets.available', {}),
    get: (name: string) => this.rpc<string | null>('secrets.get', { name }),
    set: (name: string, value: string) => this.rpc<boolean>('secrets.set', { name, value }),
    delete: (name: string) => this.rpc<boolean>('secrets.delete', { name }),
  }

  readonly storage = {
    info: () => this.rpc<StorageInfo>('storage.info', {}),
    getUserFolder: (name: UserFolderName) =>
      this.rpc<string>('storage.getUserFolder', { name }),
    getAppFolder: (name: AppFolderName) =>
      this.rpc<string>('storage.getAppFolder', { name }),
  }

  readonly system = {
    info: () => this.rpc<SystemInfo>('system.info', {}),
    capabilities: () => this.rpc<SystemCapabilities>('system.capabilities', {}),
  }

  readonly dialogs = {
    pickDirectory: (options: PickDirectoryOptions = {}) =>
      this.rpc<PickDirectoryResult>('dialogs.pickDirectory', { ...options }),
    openFiles: (options: OpenFilesOptions = {}) =>
      this.rpc<OpenFilesResult>('dialogs.openFiles', { ...options }),
    saveFile: (options: SaveFileOptions = {}) =>
      this.rpc<SaveFileResult>('dialogs.saveFile', { ...options }),
  }

  readonly shell = {
    openExternal: (url: string) => this.rpc<boolean>('shell.openExternal', { url }),
    openPath: (path: string) => this.rpc<boolean>('shell.openPath', { path }),
    showItemInFolder: (path: string) =>
      this.rpc<boolean>('shell.showItemInFolder', { path }),
    trashItem: (path: string) => this.rpc<boolean>('shell.trashItem', { path }),
  }

  readonly launch = {
    info: (app?: string) =>
      this.rpc<LaunchInfo>('launch.info', app === undefined ? {} : { app }),
    isProtocolRegistered: (scheme: string, app?: string) =>
      this.rpc<ProtocolStatus>(
        'launch.isProtocolRegistered',
        app === undefined ? { scheme } : { scheme, app }
      ),
    registerProtocol: (id: string, scheme: string) =>
      this.rpc<ProtocolRegistration>('launch.registerProtocol', { id, scheme }),
    unregisterProtocol: (id: string, scheme: string) =>
      this.rpc<ProtocolRegistration>('launch.unregisterProtocol', { id, scheme }),
    dispatch: (params: LaunchDispatchParams) =>
      this.rpc<LaunchDispatchResult>('launch.dispatch', params as unknown as Params),
    onLaunch: (
      handler: (payload: LaunchPayload) => void,
      options?: SubscribeOptions
    ): Promise<Subscription> => {
      if (!this.appId) throw new AkbuzatConfigError('Missing AKBUZAT_APP_ID')
      return this.events.subscribe<LaunchPayload>(
        `launch.received.${this.appId}`,
        (msg) => handler(msg.data),
        options
      )
    },
  }

  readonly notifications = {
    show: (message: NotificationSpec) => this.rpc<boolean>('notifications.show', { ...message }),
    close: (id: string) => this.rpc<boolean>('notifications.close', { id }),
  }

  readonly shortcuts = {
    capabilities: () => this.rpc<ShortcutCapabilities>('shortcuts.capabilities'),
    list: () => this.rpc<ShortcutState[]>('shortcuts.list'),
    register: ({ id, keys, mode }: { id: string; keys: string; mode?: ShortcutMode }) =>
      this.rpc<boolean>(
        'shortcuts.register',
        mode === undefined ? { id, keys } : { id, keys, mode }
      ),
    unregister: (id: string) => this.rpc<boolean>('shortcuts.unregister', { id }),
    onAction: <T = unknown>(
      handler: (event: ShortcutActionEvent<T>) => void,
      options?: SubscribeOptions
    ): Promise<Subscription> => {
      if (!this.appId) throw new AkbuzatConfigError('Missing AKBUZAT_APP_ID')
      return this.events.subscribe<ShortcutActionEvent<T>>(
        `shortcuts.action.${this.appId}`,
        (msg) => handler(msg.data),
        options
      )
    },
  }

  /**
   * System tray icon and menu management (`tray.*`).
   */
  readonly tray = {
    list: () => this.rpc<TrayListResponse>('tray.list'),
    get: (app?: string) => this.rpc<TrayState>('tray.get', app === undefined ? {} : { app }),
    set: (spec: TraySpec & { app?: string }) =>
      this.rpc<TrayState>('tray.set', spec as unknown as Params),
    clear: (app?: string) => this.rpc<boolean>('tray.clear', app === undefined ? {} : { app }),
    onAction: <T = unknown>(
      handler: (event: TrayActionEvent<T>) => void,
      onErrorOrOptions?: ((err: unknown) => void) | (SubscribeOptions & { app?: string })
    ): Promise<Subscription> => {
      const options: SubscribeOptions & { app?: string } =
        typeof onErrorOrOptions === 'function'
          ? { onError: onErrorOrOptions }
          : (onErrorOrOptions ?? {})
      const targetApp = options.app ?? this.appId
      if (!targetApp) {
        throw new AkbuzatConfigError('Missing AKBUZAT_APP_ID (pass { app } or set AKBUZAT_APP_ID)')
      }
      return this.events.subscribe<TrayActionEvent<T>>(
        `tray.action.${targetApp}`,
        (msg) => handler(msg.data),
        options
      )
    },
  }

  /**
   * Remote Hub client pairing and QR code generation (`clients.*`).
   */
  readonly clients = {
    list: () => this.rpc<PairedClientSummary[]>('clients.list'),
    pair: (params: ClientPairParams) =>
      this.rpc<ClientPairResult>('clients.pair', params as unknown as Params),
    revoke: (id: string) => this.rpc<boolean>('clients.revoke', { id }),
    qr: (id: string) => this.rpc<ClientQrResult>('clients.qr', { id }),
  }

  /**
   * Closes any open WebSocket event streams.
   */
  close(): void {
    this.transport.close()
  }

  [Symbol.dispose](): void {
    this.close()
  }
}

/**
 * Creates a configured `AkbuzatClient`.
 */
export function createClient(options: AkbuzatClientOptions = {}): AkbuzatClient {
  return new AkbuzatClient(options)
}

/**
 * Connects to Akbuzat if credentials are present in the environment, or returns `null` when running standalone.
 */
export function connectOptional(options: AkbuzatClientOptions = {}): AkbuzatClient | null {
  return AkbuzatClient.tryFromEnv(options.env ?? process.env, options)
}

/**
 * Ergonomic factory function compatible with both `akbuzat(process.env)` and `akbuzat(options)`.
 *
 * Backend only. Never bundle a process or operator credential into browser code.
 */
export function akbuzat(
  envOrOptions?: Record<string, string | undefined> | AkbuzatClientOptions
): AkbuzatClient {
  if (!envOrOptions) {
    return new AkbuzatClient()
  }
  if (isClientOptions(envOrOptions)) {
    return new AkbuzatClient(envOrOptions)
  }
  return new AkbuzatClient({ env: envOrOptions })
}

function isClientOptions(
  value: Record<string, string | undefined> | AkbuzatClientOptions
): value is AkbuzatClientOptions {
  return (
    'apiUrl' in value ||
    'token' in value ||
    'appId' in value ||
    'runtimeDir' in value ||
    'env' in value ||
    'timeoutMs' in value ||
    'autoReconnect' in value ||
    'reconnectDelayMs' in value ||
    'fetch' in value
  )
}

function sleep(ms: number, signal?: AbortSignal): Promise<void> {
  return new Promise((resolve, reject) => {
    if (signal?.aborted) {
      reject(signal.reason ?? new Error('Aborted'))
      return
    }
    const timer = setTimeout(() => {
      signal?.removeEventListener('abort', onAbort)
      resolve()
    }, ms)
    const onAbort = () => {
      clearTimeout(timer)
      reject(signal?.reason ?? new Error('Aborted'))
    }
    signal?.addEventListener('abort', onAbort, { once: true })
  })
}
