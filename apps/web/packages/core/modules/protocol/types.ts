import { z } from "zod";

export const AKBUZAT_ID_PATTERN = /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/;
export const HEX_64_PATTERN = /^[0-9a-fA-F]{64}$/;

export function isValidAkbuzatId(id: string): boolean {
  return id.length > 0 && id.length <= 63 && AKBUZAT_ID_PATTERN.test(id);
}

export function isHex64(value: string): boolean {
  return HEX_64_PATTERN.test(value);
}

export const jsonRpcErrorSchema = z.object({
  code: z.number(),
  message: z.string(),
});

export type JsonRpcError = z.infer<typeof jsonRpcErrorSchema>;

export interface JsonRpcRequest {
  jsonrpc: "2.0";
  id: number | string;
  method: string;
  params?: Record<string, unknown>;
}

export interface JsonRpcResponse<T = unknown> {
  jsonrpc: "2.0";
  id: number | string | null;
  result?: T;
  error?: JsonRpcError;
}

export const leaseSchema = z.object({
  id: z.string(),
  reason: z.string(),
  ttl: z.number(),
  remainingMs: z.number(),
});

export type LeaseInfo = z.infer<typeof leaseSchema>;

export const appLogEntrySchema = z.object({
  seq: z.number(),
  tsMs: z.number(),
  stream: z.enum(["stdout", "stderr"]),
  line: z.string(),
});

export type AppLogEntry = z.infer<typeof appLogEntrySchema>;

export const appLogsResponseSchema = z.object({
  id: z.string(),
  lines: z.array(appLogEntrySchema),
});

export type AppLogsResponse = z.infer<typeof appLogsResponseSchema>;

export const configReloadResultSchema = z.object({
  reloaded: z.boolean(),
  added: z.array(z.string()),
  updated: z.array(z.string()),
  removed: z.array(z.string()),
});

export type ConfigReloadResult = z.infer<typeof configReloadResultSchema>;

export const restartPolicySchema = z.enum(["no", "on-failure", "always"]);
export type RestartPolicy = z.infer<typeof restartPolicySchema>;

export const autostartPhaseSchema = z.enum([
  "pending",
  "waiting-deps",
  "delayed",
  "starting",
  "retrying",
  "running",
  "failed",
  "skipped",
  "stopped",
]);
export type AutostartPhase = z.infer<typeof autostartPhaseSchema>;

export const autostartAppStatusSchema = z.object({
  id: z.string(),
  autostart: z.boolean(),
  implicitDependency: z.boolean(),
  order: z.number(),
  delaySeconds: z.number(),
  restart: restartPolicySchema,
  restartDelaySeconds: z.number().optional(),
  maxRestarts: z.number().nullable().optional(),
  dependsOn: z.array(z.string()),
  phase: autostartPhaseSchema,
  running: z.boolean(),
  attempts: z.number(),
  restarts: z.number(),
  restartPending: z.boolean().optional(),
  nextRestartInMs: z.number().nullable().optional(),
  restartExhausted: z.boolean().optional(),
  lastExitCode: z.number().nullable().optional(),
  lastError: z.string().nullable().optional(),
  startedAtMs: z.number().nullable().optional(),
  finishedAtMs: z.number().nullable().optional(),
});
export type AutostartAppStatus = z.infer<typeof autostartAppStatusSchema>;

export const autostartStatusSchema = z.object({
  enabled: z.boolean(),
  configEnabled: z.boolean(),
  disabledByEnv: z.boolean(),
  maxConcurrency: z.number(),
  retries: z.number(),
  retryDelaySeconds: z.number(),
  running: z.boolean(),
  runId: z.number(),
  startedAtMs: z.number().nullable().optional(),
  finishedAtMs: z.number().nullable().optional(),
  apps: z.array(autostartAppStatusSchema),
});
export type AutostartStatus = z.infer<typeof autostartStatusSchema>;

export const autostartRunResultSchema = z.object({
  started: z.boolean(),
  runId: z.number(),
  queued: z.array(z.string()),
  reason: z.string().optional(),
});
export type AutostartRunResult = z.infer<typeof autostartRunResultSchema>;

export const appStatusSchema = z.object({
  id: z.string(),
  running: z.boolean(),
  runtime: z.enum(["process", "docker", "podman", "compose", "static"]).optional(),
  transport: z.enum(["tcp", "unix", "none", "static"]).optional(),
  lifetime: z.enum(["tabs", "manual"]).optional(),
  graceSeconds: z.number().optional(),
  readyCheck: z.enum(["http", "tcp", "none"]).optional(),
  readyPath: z.string().optional(),
  startTimeoutSeconds: z.number().optional(),
  stopTimeoutSeconds: z.number().optional(),
  dependsOn: z.array(z.string()).optional(),
  autostart: z.boolean().optional(),
  autostartOrder: z.number().optional(),
  autostartDelaySeconds: z.number().optional(),
  restart: restartPolicySchema.optional(),
  restartDelaySeconds: z.number().optional(),
  maxRestarts: z.number().nullable().optional(),
  restarts: z.number().optional(),
  restartPending: z.boolean().optional(),
  nextRestartInMs: z.number().nullable().optional(),
  restartExhausted: z.boolean().optional(),
  lastExitCode: z.number().nullable().optional(),
  lastError: z.string().nullable().optional(),
  image: z.string().nullable().optional(),
  composeFiles: z.array(z.string()).nullable().optional(),
  staticRoot: z.string().nullable().optional(),
  spa: z.boolean().nullable().optional(),
  staticIndex: z.string().nullable().optional(),
  staticBrowse: z.boolean().nullable().optional(),
  url: z.string().nullable().optional(),
  domains: z.array(z.string()).optional(),
  leases: z.array(leaseSchema).optional(),
  proxyable: z.boolean().optional(),
});

export type AppStatus = z.infer<typeof appStatusSchema>;

export const metricsSourceSchema = z.enum(["procfs", "docker", "podman", "none"]);

export const appMetricsSchema = z.object({
  id: z.string(),
  running: z.boolean(),
  runtime: z.enum(["process", "docker", "podman", "compose", "static"]),
  available: z.boolean(),
  source: metricsSourceSchema,
  sampledAtMs: z.number().nullable(),
  intervalMs: z.number(),
  cpuPercent: z.number().nullable(),
  memoryBytes: z.number().nullable(),
  processCount: z.number().nullable(),
  reason: z.string().nullable(),
});
export type AppMetrics = z.infer<typeof appMetricsSchema>;

export const apiSchemaMethodSchema = z.object({
  method: z.string(),
  params: z.string(),
});

export const apiSchemaResponseSchema = z.object({
  version: z.number(),
  methods: z.array(apiSchemaMethodSchema),
});

export type ApiSchemaResponse = z.infer<typeof apiSchemaResponseSchema>;

export const akbuzatEventSchema = z.object({
  topic: z.string(),
  source: z.string().nullable().optional(),
  data: z.unknown().optional(),
});

export type AkbuzatEvent = z.infer<typeof akbuzatEventSchema>;

export const selfInfoSchema = z.object({
  app: z.string().nullable(),
  admin: z.boolean(),
  permissions: z.array(z.string()),
});

export type SelfInfo = z.infer<typeof selfInfoSchema>;

export const peerInvitationSchema = z.object({
  hub: z.string().min(1),
  route: z.string().regex(HEX_64_PATTERN, "Маршрут должен состоять из 64 hex-символов"),
  public: z.union([
    z.array(z.number().int().min(0).max(255)).length(32),
    z.string().regex(HEX_64_PATTERN, "Публичный ключ должен быть 32 байтами или 64 hex-символами"),
  ]),
});

export interface PeerInvitation {
  hub: string;
  route: string;
  public: number[];
}

export const remoteClientStatusSchema = z.object({
  state: z.string(),
  activeSessions: z.number(),
  lastConnectedAtMs: z.number().nullable().optional(),
  lastError: z.string().nullable().optional(),
});

export type RemoteClientStatus = z.infer<typeof remoteClientStatusSchema>;

export const pairedClientSummarySchema = z.object({
  id: z.string(),
  hub: z.string(),
  routePrefix: z.string(),
  publicHex: z.string(),
  permissions: z.array(z.string()),
  status: remoteClientStatusSchema.optional(),
});

export type PairedClientSummary = z.infer<typeof pairedClientSummarySchema>;

export const hubConfigSchema = z.object({
  url: z.string().nullable(),
  hasToken: z.boolean(),
});

export type HubConfigInfo = z.infer<typeof hubConfigSchema>;

export interface ProxySessionResponse {
  app: string;
  invitation: PeerInvitation;
  expiresAtMs: number;
}

export const operatorSessionSchema = z.object({
  authenticated: z.boolean(),
  runtimeDir: z.string().nullable(),
});

export type OperatorSession = z.infer<typeof operatorSessionSchema>;
