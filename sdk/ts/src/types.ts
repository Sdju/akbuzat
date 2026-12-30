/**
 * Complete TypeScript types for Akbuzat API v1 (JSON-RPC methods, events, tray, autostart, config).
 */

export type JsonObject = Record<string, unknown>
export type Params = Record<string, unknown>

// ---------------------------------------------------------------------------
// API Introspection & Identity
// ---------------------------------------------------------------------------

export interface ApiMethodDescription {
  method: string
  params: string
}

export interface ApiSchema {
  version: number
  methods: ApiMethodDescription[]
}

export interface SelfInfo {
  app: string | null
  admin: boolean
  permissions: string[]
}

export type PermissionState = 'granted' | 'pending' | 'denied' | 'prompt'

export interface PermissionQueryResult {
  name: string
  state: PermissionState
  declared: boolean
}

export interface PermissionRequestResult {
  id: string | null
  name: string
  status: 'granted' | 'pending'
}

export interface PermissionChangedEvent {
  app: string
  effective: string[]
  granted: string[]
  revoked: string[]
  denied: string[]
}

export type UserFolderName = 'downloads' | 'documents' | 'desktop'
export type AppFolderName = 'data' | 'config' | 'cache' | 'logs'

export interface StorageAppFolders {
  data: string | null
  config: string | null
  cache: string | null
  logs: string | null
}

export interface StorageUserFolders {
  downloads: string | null
  documents: string | null
  desktop: string | null
}

export interface StorageInfo {
  app: string
  runtime: string
  containerized: boolean
  appFolders?: StorageAppFolders
  userFolders?: StorageUserFolders
}

// ---------------------------------------------------------------------------
// Lifecycle Leases
// ---------------------------------------------------------------------------

export interface LeaseGrant {
  id: string
  ttl: number
  preventSleep?: boolean
}

export interface LeaseInfo {
  id: string
  reason: string
  ttl: number
  remainingMs: number
  preventSleep?: boolean
}

export interface HoldOptions {
  /** Lease TTL in seconds (1..3600, default 60). */
  ttl?: number
  /** Also inhibit host system sleep for the lifetime of this hold (requires `power.inhibit`). */
  preventSleep?: boolean
  /** Target application ID (operator only). */
  app?: string
  /** Optional error callback when automatic renewal fails. */
  onRenewError?: (err: unknown) => void
}

// ---------------------------------------------------------------------------
// Power (Sleep Inhibition)
// ---------------------------------------------------------------------------

export interface PowerGrant {
  id: string
  ttl: number
  backend: string
}

export interface PowerLeaseInfo {
  id: string
  reason: string
  ttl: number
  remainingMs: number
  backend: string
}

export interface PowerInhibitOptions {
  /** Lease TTL in seconds (1..3600, default 300). */
  ttl?: number
  /** Target application ID (operator only). */
  app?: string
}

// ---------------------------------------------------------------------------
// Applications & Configuration
// ---------------------------------------------------------------------------

export type AppRuntime = 'process' | 'docker' | 'podman' | 'compose' | 'static'
export type AppTransport = 'tcp' | 'unix' | 'none' | 'static'
export type AppLifetime = 'tabs' | 'manual'
export type ReadyCheck = 'http' | 'tcp' | 'none'
export type PullPolicy = 'missing' | 'always' | 'never'
export type RestartPolicy = 'no' | 'on-failure' | 'always'

export interface ContainerConfig {
  image: string
  port?: number
  command?: string[]
  volumes?: string[]
  ports?: string[]
  network?: string
  pull?: PullPolicy
  extra_args?: string[]
  api_access?: boolean
}

export interface ComposeConfig {
  files?: string[]
  project?: string
  service?: string
  port?: number
  profiles?: string[]
  build?: boolean
  engine?: string
  api_access?: boolean
}

export interface StaticConfig {
  root?: string
  spa?: boolean
  index?: string
  browse?: boolean
}

export interface AppConfig {
  id: string
  runtime?: AppRuntime
  argv?: string[]
  permissions?: string[]
  transport?: AppTransport
  cwd?: string
  lifetime?: AppLifetime
  grace_seconds?: number
  env?: Record<string, string>
  ready_check?: ReadyCheck
  ready_path?: string
  start_timeout_seconds?: number
  stop_timeout_seconds?: number
  depends_on?: string[]
  autostart?: boolean
  autostart_order?: number
  autostart_delay_seconds?: number
  restart?: RestartPolicy
  restart_delay_seconds?: number
  max_restarts?: number
  container?: ContainerConfig
  compose?: ComposeConfig
  static?: StaticConfig
  window?: WindowConfig
  tray?: TraySpec
  shortcuts?: Array<{ id: string; keys: string; action: TrayAction; mode?: ShortcutMode }>
  domain?: string
  aliases?: string[]
  wildcard?: boolean
}

export type MetricsSource = 'procfs' | 'docker' | 'podman' | 'none'

export interface AppMetrics {
  id: string
  running: boolean
  runtime: AppRuntime
  available: boolean
  source: MetricsSource
  sampledAtMs: number | null
  intervalMs: number
  cpuPercent: number | null
  memoryBytes: number | null
  processCount: number | null
  reason: string | null
}

export interface AppStatus {
  id: string
  running: boolean
  runtime?: AppRuntime
  transport?: AppTransport
  lifetime?: AppLifetime
  graceSeconds?: number
  readyCheck?: ReadyCheck
  readyPath?: string
  startTimeoutSeconds?: number
  stopTimeoutSeconds?: number
  dependsOn?: string[]
  autostart?: boolean
  autostartOrder?: number
  autostartDelaySeconds?: number
  restart?: RestartPolicy
  restartDelaySeconds?: number
  maxRestarts?: number | null
  restarts?: number
  restartPending?: boolean
  nextRestartInMs?: number | null
  restartExhausted?: boolean
  lastExitCode?: number | null
  lastError?: string | null
  image?: string | null
  composeFiles?: string[] | null
  staticRoot?: string | null
  spa?: boolean | null
  staticIndex?: string | null
  staticBrowse?: boolean | null
  url?: string | null
  domains?: string[]
  leases?: LeaseInfo[]
}

export interface AppLogEntry {
  seq: number
  tsMs: number
  stream: 'stdout' | 'stderr'
  line: string
}

export interface AppLogsResponse {
  id: string
  lines: AppLogEntry[]
}

export interface AppAddResult {
  id: string
  added: boolean
  persisted: boolean
}

export interface AppRemoveResult {
  id: string
  removed: boolean
  persisted: boolean
}

export interface ConfigReloadResult {
  reloaded: boolean
  added: string[]
  updated: string[]
  removed: string[]
}

// ---------------------------------------------------------------------------
// Autostart & Supervision
// ---------------------------------------------------------------------------

export type AutostartPhase =
  | 'pending'
  | 'waiting-deps'
  | 'delayed'
  | 'starting'
  | 'retrying'
  | 'running'
  | 'failed'
  | 'skipped'
  | 'stopped'

export interface AutostartAppStatus {
  id: string
  autostart: boolean
  implicitDependency: boolean
  order: number
  delaySeconds: number
  restart: RestartPolicy
  restartDelaySeconds: number
  maxRestarts: number | null
  dependsOn: string[]
  phase: AutostartPhase
  running: boolean
  attempts: number
  restarts: number
  restartPending: boolean
  nextRestartInMs: number | null
  restartExhausted: boolean
  lastExitCode: number | null
  lastError: string | null
  startedAtMs: number | null
  finishedAtMs: number | null
}

export interface AutostartStatus {
  enabled: boolean
  configEnabled: boolean
  disabledByEnv: boolean
  maxConcurrency: number
  retries: number
  retryDelaySeconds: number
  running: boolean
  runId: number
  startedAtMs: number | null
  finishedAtMs: number | null
  apps: AutostartAppStatus[]
}

export interface AutostartRunResult {
  started: boolean
  runId: number
  queued: string[]
  reason?: string
}

export interface AutostartSetParams {
  id: string
  enabled?: boolean
  order?: number
  delaySeconds?: number
  restart?: RestartPolicy
  restartDelaySeconds?: number
  maxRestarts?: number | null
  persist?: boolean
}

export interface AutostartSetResult {
  id: string
  autostart: boolean
  autostartOrder: number
  autostartDelaySeconds: number
  restart: RestartPolicy
  restartDelaySeconds: number
  maxRestarts: number | null
  persisted: boolean
}

// ---------------------------------------------------------------------------
// Remote Clients & Hub Pairing
// ---------------------------------------------------------------------------

export interface PairedClientSummary {
  id: string
  hub: string
  routePrefix: string
  publicHex: string
  permissions: string[]
}

export interface PeerInvitation {
  hub: string
  route: string
  public: number[]
}

export interface ClientPairParams {
  id: string
  hub: string
  publicKey: string
  permissions?: string[]
}

export interface ClientPairResult {
  invitation: PeerInvitation
  qrDataUrl: string | null
}

export interface ClientQrResult {
  dataUrl: string
}

// ---------------------------------------------------------------------------
// System Tray
// ---------------------------------------------------------------------------

export type TrayStatus = 'active' | 'passive' | 'attention'

export type TrayIcon =
  | string
  | { path: string }
  | { pngBase64: string }
  | { name: string }

export type TrayAction =
  | { type: 'open_url'; path?: string }
  | { type: 'open_window'; path?: string }
  | { type: 'app_start' }
  | { type: 'app_stop' }
  | { type: 'app_restart' }
  | { type: 'event'; id: string; data?: unknown }

export type TrayMenuItem =
  | { separator: true }
  | {
      id: string
      label: string
      enabled?: boolean
      checked?: boolean
      action?: TrayAction
      items?: TrayMenuItem[]
    }

export interface TraySpec {
  title?: string
  tooltip?: string
  icon?: TrayIcon
  status?: TrayStatus
  click?: TrayAction
  items?: TrayMenuItem[]
}

export interface TrayState {
  app: string
  active: boolean
  dynamic: boolean
  backend: string
  available: boolean
  tray: TraySpec | null
}

export interface TrayListResponse {
  backend: string
  available: boolean
  apps: TrayState[]
}

export type NotificationAction =
  | { type: 'open_url'; path: string }
  | { type: 'open_window'; path: string }

export interface NotificationSpec {
  id: string
  title: string
  body?: string
  action?: NotificationAction
}

export type ShortcutMode = 'trigger' | 'hold'

export type ShortcutPhase = 'pressed' | 'released'

export type ShortcutReleaseReason = 'released' | 'unregistered' | 'reassigned' | 'lost'

export interface ShortcutFeatureSupport {
  register: boolean
  hold: boolean
  capture: boolean
  mouse: boolean
  scancodes: boolean
}

export interface ShortcutCapabilities {
  available: boolean
  backend: 'kglobalaccel' | 'portal' | 'none' | (string & {})
  features: ShortcutFeatureSupport
  reason?: string
}

export interface ShortcutState {
  app: string
  id: string
  keys: string
  mode: ShortcutMode
  dynamic: boolean
  status: 'pending' | 'active' | 'conflict' | 'rejected' | 'unavailable' | 'denied'
  held: boolean
}

export interface ShortcutActionEvent<T = unknown> {
  app: string
  shortcut: string
  id: string
  data: T | null
  phase: ShortcutPhase
  reason?: ShortcutReleaseReason
}

export interface LaunchPayload {
  id: string
  app: string
  coldStart: boolean
  receivedAt: number
  url?: string
  files?: string[]
  args?: string[]
}

export interface LaunchInfo {
  app: string
  instanceId: string
  startedAt: number
  protocols: string[]
  initial?: LaunchPayload
}

export interface LaunchDispatchParams {
  id: string
  url?: string
  files?: string[]
  args?: string[]
}

export interface LaunchDispatchResult {
  id: string
  app: string
  coldStart: boolean
  openedBrowser: boolean
}

export interface ProtocolRegistration {
  id: string
  scheme: string
  registered: boolean
  changed: boolean
}

export interface ProtocolStatus {
  app: string
  scheme: string
  registered: boolean
}

export interface TrayActionEvent<T = unknown> {
  app: string
  kind: 'activate' | 'menu'
  id: string
  data?: T
}

// ---------------------------------------------------------------------------
// Events & Subscriptions
// ---------------------------------------------------------------------------

export interface EventMessage<T = unknown> {
  topic: string
  source: string | null
  data: T
}

export interface AppLifecycleEvent {
  app: string
  state: string
  restarts: number
  restartPending: boolean
  nextRestartInMs: number | null
  restartExhausted: boolean
  exitCode: number | null
  error: string | null
}

export interface AutostartStatusEvent {
  runId: number
  app: string
  phase: AutostartPhase
  implicitDependency: boolean
  attempts: number
  lastError: string | null
  startedAtMs: number | null
  finishedAtMs: number | null
}

export interface AutostartCompletedEvent {
  runId: number
  running: number
  failed: number
  skipped: number
}

export interface Subscription {
  readonly topic: string
  readonly closed: boolean
  close(): void
}

export interface SubscribeOptions {
  onError?: (err: unknown) => void
  signal?: AbortSignal
}

// ---------------------------------------------------------------------------
// Services
// ---------------------------------------------------------------------------

export interface ServiceCallOptions {
  operation?: string
  signal?: AbortSignal
  timeoutMs?: number
}

// ---------------------------------------------------------------------------
// Client Configuration & Environment
// ---------------------------------------------------------------------------

export interface AkbuzatEnv {
  apiUrl?: string
  token?: string
  appId?: string
  instanceId?: string
  serviceToken?: string
  appUrl?: string
  appDomains: string[]
  port?: number
  runtimeDir?: string
  isManaged: boolean
}

export interface AkbuzatClientOptions {
  /** Direct API RPC endpoint URL (e.g. `http://127.0.0.1:12345/api/v1/rpc`). */
  apiUrl?: string
  /** Bearer token (app session token or operator token). */
  token?: string
  /** Application ID (defaults to `AKBUZAT_APP_ID` when present). */
  appId?: string
  /** Operator runtime directory containing `client.json` (defaults to `AKBUZAT_RUNTIME`). */
  runtimeDir?: string
  /** Environment map to read `AKBUZAT_*` variables from (defaults to `process.env`). */
  env?: Record<string, string | undefined>
  /** Default HTTP RPC timeout in milliseconds (default: 60_000). */
  timeoutMs?: number
  /** Automatically reconnect WebSocket event stream on unexpected disconnects (default: true). */
  autoReconnect?: boolean
  /** Initial reconnect delay in milliseconds (default: 500, exponential backoff up to 15_000). */
  reconnectDelayMs?: number
  /** Custom fetch implementation (defaults to `globalThis.fetch`). */
  fetch?: typeof globalThis.fetch
}

export interface DesktopResult {
  id: string
  installed: boolean
  changed: boolean
}

export interface DialogFileFilter {
  name: string
  extensions: string[]
}

export interface PickDirectoryOptions {
  title?: string
  defaultPath?: string
}

export interface OpenFilesOptions {
  title?: string
  defaultPath?: string
  multiple?: boolean
  filters?: DialogFileFilter[]
}

export interface SaveFileOptions {
  title?: string
  defaultPath?: string
  defaultName?: string
  filters?: DialogFileFilter[]
}

export interface PickDirectoryResult {
  canceled: boolean
  path: string | null
}

export interface OpenFilesResult {
  canceled: boolean
  paths: string[]
}

export interface SaveFileResult {
  canceled: boolean
  path: string | null
}

// ---------------------------------------------------------------------------
// System Info & Capabilities (`system.*`)
// ---------------------------------------------------------------------------

export interface SystemInfo {
  os: string
  arch: string
  locale: string | null
  locales: string[]
  graphicalSession: boolean
  sessionType?: string
  desktop?: string
}

export interface CapabilityStatus {
  available: boolean
  osSupported: boolean
  adapterAvailable: boolean
  permitted: boolean
  backend: string
  permissions: string[]
  grantedPermissions: string[]
  reason?: string
}

export interface SystemCapabilities {
  graphicalSession: boolean
  capabilities: Record<string, CapabilityStatus>
}

// ---------------------------------------------------------------------------
// Application Windows (`windows.*` & `apps.open`)
// ---------------------------------------------------------------------------

export type WindowMode = 'app' | 'tab'
export type WindowBrowser = 'auto' | 'system' | 'chromium' | 'chrome' | 'brave' | 'edge' | 'vivaldi'

export interface WindowConfig {
  mode?: WindowMode
  browser?: WindowBrowser
  width?: number
  height?: number
  profile?: string
}

export interface WindowOpenOptions {
  path?: string
  mode?: WindowMode
  browser?: WindowBrowser
  width?: number
  height?: number
  profile?: string
}

export interface WindowOpenForOptions extends WindowOpenOptions {
  app?: string
}

export interface WindowOpenResult {
  id: string
  url: string
  mode: WindowMode
  requestedMode: WindowMode
  browser: string
  fallback: boolean
}
