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

export const appStatusSchema = z.object({
  id: z.string(),
  running: z.boolean(),
  url: z.string().nullable().optional(),
  domains: z.array(z.string()).optional(),
  leases: z.array(leaseSchema).optional(),
});

export type AppStatus = z.infer<typeof appStatusSchema>;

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

export const pairedClientSummarySchema = z.object({
  id: z.string(),
  hub: z.string(),
  routePrefix: z.string(),
  publicHex: z.string(),
  permissions: z.array(z.string()),
});

export type PairedClientSummary = z.infer<typeof pairedClientSummarySchema>;

export const operatorSessionSchema = z.object({
  authenticated: z.boolean(),
  runtimeDir: z.string().nullable(),
});

export type OperatorSession = z.infer<typeof operatorSessionSchema>;
