/**
 * Helpers for implementing Akbuzat HTTP and STDIO service providers and `/healthz` endpoints.
 */

import { timingSafeEqual } from 'node:crypto'
import type { IncomingMessage, ServerResponse } from 'node:http'
import { AkbuzatRpcError, RpcErrorCode } from './errors.ts'
import type { Params } from './types.ts'

export type ServiceMethodHandler<TParams = Params, TResult = unknown> = (
  params: TParams,
  context: ServiceCallContext
) => Promise<TResult> | TResult

export type ServiceMethodMap = Record<string, ServiceMethodHandler<any, any>>

export interface ServiceCallContext {
  id: number | string | null
  method: string
}

export interface ServiceHandlerOptions {
  /** Expected bearer token (defaults to `env.AKBUZAT_SERVICE_TOKEN`). */
  serviceToken?: string
  /** Environment map used when `serviceToken` is omitted (defaults to `process.env`). */
  env?: Record<string, string | undefined>
  /** Maximum request body size in bytes (default: 1 MiB). */
  maxBodyBytes?: number
  /** Disable bearer token check (only for local unit testing). */
  allowUnauthenticated?: boolean
}

export interface JsonRpcServiceResponse {
  jsonrpc: '2.0'
  id: number | string | null
  result?: unknown
  error?: { code: number; message: string }
}

const DEFAULT_MAX_BODY_BYTES = 1024 * 1024

/**
 * Constant-time verification of `Authorization: Bearer <AKBUZAT_SERVICE_TOKEN>`.
 */
export function verifyServiceToken(
  authorizationHeader: string | string[] | null | undefined,
  expectedToken: string | undefined = process.env.AKBUZAT_SERVICE_TOKEN
): boolean {
  if (!expectedToken) return false
  const raw = Array.isArray(authorizationHeader) ? authorizationHeader[0] : authorizationHeader
  if (!raw || !raw.startsWith('Bearer ')) return false
  const provided = raw.slice('Bearer '.length)
  const a = Buffer.from(provided, 'utf8')
  const b = Buffer.from(expectedToken, 'utf8')
  if (a.length !== b.length) return false
  return timingSafeEqual(a, b)
}

/**
 * Dispatches a parsed or raw JSON-RPC 2.0 service request against `methods`.
 */
export async function dispatchServiceRequest(
  rawBody: string,
  methods: ServiceMethodMap
): Promise<{ status: number; response: JsonRpcServiceResponse }> {
  let payload: unknown
  try {
    payload = JSON.parse(rawBody)
  } catch {
    return {
      status: 400,
      response: {
        jsonrpc: '2.0',
        id: null,
        error: { code: RpcErrorCode.PARSE_ERROR, message: 'parse error' },
      },
    }
  }

  if (typeof payload !== 'object' || payload === null || Array.isArray(payload)) {
    return {
      status: 400,
      response: {
        jsonrpc: '2.0',
        id: null,
        error: { code: RpcErrorCode.INVALID_REQUEST, message: 'invalid request' },
      },
    }
  }

  const req = payload as Record<string, unknown>
  const id =
    typeof req.id === 'number' || typeof req.id === 'string' || req.id === null ? req.id : null

  if (req.jsonrpc !== '2.0' || typeof req.method !== 'string') {
    return {
      status: 400,
      response: {
        jsonrpc: '2.0',
        id,
        error: { code: RpcErrorCode.INVALID_REQUEST, message: 'invalid request' },
      },
    }
  }

  const handler = Object.prototype.hasOwnProperty.call(methods, req.method)
    ? methods[req.method]
    : undefined

  if (!handler) {
    return {
      status: 200,
      response: {
        jsonrpc: '2.0',
        id,
        error: { code: RpcErrorCode.METHOD_NOT_FOUND, message: 'method not found' },
      },
    }
  }

  const params = req.params ?? {}
  if (typeof params !== 'object' || params === null || Array.isArray(params)) {
    return {
      status: 200,
      response: {
        jsonrpc: '2.0',
        id,
        error: { code: RpcErrorCode.INVALID_PARAMS, message: 'invalid params' },
      },
    }
  }

  try {
    const result = await handler(params as Params, { id, method: req.method })
    return {
      status: 200,
      response: {
        jsonrpc: '2.0',
        id,
        result: result === undefined ? null : result,
      },
    }
  } catch (err) {
    if (err instanceof AkbuzatRpcError) {
      return {
        status: 200,
        response: {
          jsonrpc: '2.0',
          id,
          error: { code: err.code, message: err.rpcMessage },
        },
      }
    }
    const message = err instanceof Error && err.message ? err.message : 'service failed'
    return {
      status: 200,
      response: {
        jsonrpc: '2.0',
        id,
        error: { code: RpcErrorCode.SERVICE_FAILED, message },
      },
    }
  }
}

export interface HttpServiceHandler {
  /**
   * Standard Web Fetch API handler `(req: Request) => Promise<Response>`.
   * Works with Hono, Bun, Deno, Next.js Route Handlers, SvelteKit, etc.
   */
  handleRequest(request: Request): Promise<Response>

  /**
   * Node.js `http.IncomingMessage` / `http.ServerResponse` handler.
   * Works with `node:http`, Express, Connect, Fastify raw routes, etc.
   */
  handleNodeHttp(req: IncomingMessage, res: ServerResponse): Promise<void>

  /**
   * Low-level JSON-RPC dispatcher for custom frameworks.
   */
  dispatch(rawBody: string): Promise<{ status: number; response: JsonRpcServiceResponse }>
}

/**
 * Creates a secure Akbuzat HTTP service endpoint handler with timing-safe
 * `AKBUZAT_SERVICE_TOKEN` authentication and body-size enforcement.
 */
export function createServiceHandler(
  methods: ServiceMethodMap,
  options: ServiceHandlerOptions = {}
): HttpServiceHandler {
  const maxBodyBytes = options.maxBodyBytes ?? DEFAULT_MAX_BODY_BYTES
  const getExpectedToken = () =>
    options.serviceToken ?? (options.env ?? process.env).AKBUZAT_SERVICE_TOKEN

  const checkAuth = (header: string | string[] | null | undefined): boolean => {
    if (options.allowUnauthenticated) return true
    return verifyServiceToken(header, getExpectedToken())
  }

  return {
    dispatch: (rawBody: string) => dispatchServiceRequest(rawBody, methods),

    async handleRequest(request: Request): Promise<Response> {
      if (request.method !== 'POST') {
        return new Response(null, { status: 405 })
      }
      if (!checkAuth(request.headers.get('authorization'))) {
        return new Response(null, { status: 403 })
      }
      const bytes = new Uint8Array(await request.arrayBuffer())
      if (bytes.byteLength > maxBodyBytes) {
        return new Response(null, { status: 413 })
      }
      const rawBody = new TextDecoder().decode(bytes)
      const { status, response } = await dispatchServiceRequest(rawBody, methods)
      return new Response(JSON.stringify(response), {
        status,
        headers: {
          'Content-Type': 'application/json; charset=utf-8',
          'Cache-Control': 'no-store',
        },
      })
    },

    async handleNodeHttp(req: IncomingMessage, res: ServerResponse): Promise<void> {
      if (req.method !== 'POST') {
        res.writeHead(405).end()
        return
      }
      if (!checkAuth(req.headers.authorization)) {
        res.writeHead(403).end()
        return
      }

      let total = 0
      const chunks: Buffer[] = []
      try {
        for await (const chunk of req) {
          const buf = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk)
          total += buf.length
          if (total > maxBodyBytes) {
            res.writeHead(413).end()
            return
          }
          chunks.push(buf)
        }
      } catch {
        res.writeHead(400).end()
        return
      }

      const rawBody = Buffer.concat(chunks).toString('utf8')
      const { status, response } = await dispatchServiceRequest(rawBody, methods)
      res.writeHead(status, {
        'Content-Type': 'application/json; charset=utf-8',
        'Cache-Control': 'no-store',
      })
      res.end(JSON.stringify(response))
    },
  }
}

/**
 * Executes a single-invocation Akbuzat STDIO service provider.
 * Reads one JSON-RPC request from `stdin`, dispatches to `methods`, and writes one JSON line to `stdout`.
 */
export async function runStdioService(
  methods: ServiceMethodMap,
  options: {
    stdin?: AsyncIterable<Buffer | string>
    stdout?: { write(chunk: string): unknown }
    maxBodyBytes?: number
  } = {}
): Promise<JsonRpcServiceResponse> {
  const stdin = options.stdin ?? process.stdin
  const stdout = options.stdout ?? process.stdout
  const maxBodyBytes = options.maxBodyBytes ?? DEFAULT_MAX_BODY_BYTES

  const chunks: Buffer[] = []
  let total = 0
  for await (const chunk of stdin) {
    const buf = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk, 'utf8')
    total += buf.length
    if (total > maxBodyBytes) {
      const errorResp: JsonRpcServiceResponse = {
        jsonrpc: '2.0',
        id: null,
        error: { code: RpcErrorCode.INVALID_REQUEST, message: 'request too large' },
      }
      stdout.write(JSON.stringify(errorResp) + '\n')
      return errorResp
    }
    chunks.push(buf)
  }

  const rawBody = Buffer.concat(chunks).toString('utf8').trim()
  const { response } = await dispatchServiceRequest(rawBody, methods)
  stdout.write(JSON.stringify(response) + '\n')
  return response
}

/**
 * Checks whether an incoming HTTP request targets Akbuzat's default health check endpoint (`/healthz`).
 */
export function isHealthCheckPath(urlOrPath: string | undefined, readyPath = '/healthz'): boolean {
  if (!urlOrPath) return false
  const pathname = urlOrPath.split('?')[0]
  return pathname === readyPath
}

/**
 * Writes a standard `200 OK` JSON health response for `node:http` servers.
 */
export function writeHealthResponse(
  res: ServerResponse,
  extra: Record<string, unknown> = {}
): void {
  res.writeHead(200, {
    'Content-Type': 'application/json; charset=utf-8',
    'Cache-Control': 'no-store',
  })
  res.end(JSON.stringify({ ok: true, ...extra }))
}
