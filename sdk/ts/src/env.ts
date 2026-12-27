import { execFileSync } from 'node:child_process'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { AkbuzatConfigError } from './errors.ts'
import type { AkbuzatClientOptions, AkbuzatEnv } from './types.ts'

export interface ResolvedCredentials {
  apiUrl: string
  token: string
  appId?: string
  env: AkbuzatEnv
}

export type AppEndpoint =
  | { type: 'tcp'; host: string; port: number }
  | { type: 'unix'; socketPath: string }

/**
 * Reads all `AKBUZAT_*` environment variables into a structured snapshot.
 */
export function readAkbuzatEnv(
  env: Record<string, string | undefined> = process.env
): AkbuzatEnv {
  const apiUrl = nonEmpty(env.AKBUZAT_API)
  const token = nonEmpty(env.AKBUZAT_TOKEN)
  const appId = nonEmpty(env.AKBUZAT_APP_ID)
  const instanceId = nonEmpty(env.AKBUZAT_INSTANCE_ID)
  const serviceToken = nonEmpty(env.AKBUZAT_SERVICE_TOKEN)
  const appUrl = nonEmpty(env.AKBUZAT_APP_URL)
  const runtimeDir = nonEmpty(env.AKBUZAT_RUNTIME)
  const rawDomains = nonEmpty(env.AKBUZAT_APP_DOMAINS)
  const appDomains = rawDomains
    ? rawDomains
        .split(',')
        .map((d) => d.trim())
        .filter(Boolean)
    : []
  const rawPort = nonEmpty(env.AKBUZAT_PORT)
  const parsedPort = rawPort && /^\d+$/.test(rawPort) ? Number(rawPort) : undefined

  return {
    apiUrl,
    token,
    appId,
    instanceId,
    serviceToken,
    appUrl,
    appDomains,
    port: parsedPort,
    runtimeDir,
    isManaged: Boolean(apiUrl && token && appId),
  }
}

/**
 * Returns `true` when the current process appears to be running as a managed Akbuzat app.
 */
export function isRunningInAkbuzat(
  env: Record<string, string | undefined> = process.env
): boolean {
  return readAkbuzatEnv(env).isManaged
}

/**
 * Resolves Akbuzat RPC credentials in priority order:
 * 1. Explicit `options.apiUrl` + `options.token`
 * 2. Environment variables `AKBUZAT_API` + `AKBUZAT_TOKEN`
 * 3. Operator `client.json` in `options.runtimeDir` or `AKBUZAT_RUNTIME`
 */
export function resolveCredentials(options: AkbuzatClientOptions = {}): ResolvedCredentials {
  const envMap = options.env ?? process.env
  const parsedEnv = readAkbuzatEnv(envMap)
  const appId = options.appId ?? parsedEnv.appId

  const explicitUrl = nonEmpty(options.apiUrl)
  const explicitToken = nonEmpty(options.token)
  if (explicitUrl || explicitToken) {
    if (!explicitUrl || !explicitToken) {
      throw new AkbuzatConfigError('Both apiUrl and token must be provided together')
    }
    return { apiUrl: explicitUrl, token: explicitToken, appId, env: parsedEnv }
  }

  if (parsedEnv.apiUrl || parsedEnv.token) {
    if (!parsedEnv.apiUrl || !parsedEnv.token) {
      throw new AkbuzatConfigError(
        'Both AKBUZAT_API and AKBUZAT_TOKEN must be set when using environment credentials'
      )
    }
    return { apiUrl: parsedEnv.apiUrl, token: parsedEnv.token, appId, env: parsedEnv }
  }

  const runtimeDir = nonEmpty(options.runtimeDir) ?? parsedEnv.runtimeDir
  if (runtimeDir) {
    const clientJsonPath = join(runtimeDir, 'client.json')
    let raw: string
    try {
      raw = readFileSync(clientJsonPath, 'utf8')
    } catch (cause) {
      throw new AkbuzatConfigError(
        `Failed to read Akbuzat operator credentials from ${clientJsonPath}`,
        { cause }
      )
    }
    let parsed: { url?: unknown; token?: unknown; keyring?: boolean }
    try {
      parsed = JSON.parse(raw) as { url?: unknown; token?: unknown }
    } catch (cause) {
      throw new AkbuzatConfigError(`Invalid JSON in ${clientJsonPath}`, { cause })
    }
    if (parsed.keyring === true) {
      try {
        parsed = JSON.parse(execFileSync('akbuzat', ['--runtime', runtimeDir, 'operator-token', '--json'], {
          encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'],
        }))
      } catch {
        throw new AkbuzatConfigError('Cannot read OS credentials via akbuzat CLI')
      }
    }
    if (typeof parsed.url !== 'string' || !parsed.url || typeof parsed.token !== 'string' || !parsed.token) {
      throw new AkbuzatConfigError(`Missing url or token in ${clientJsonPath}`)
    }
    return {
      apiUrl: parsed.url,
      token: parsed.token,
      appId,
      env: parsedEnv,
    }
  }

  throw new AkbuzatConfigError(
    'Missing Akbuzat credentials: pass { apiUrl, token }, set AKBUZAT_API/AKBUZAT_TOKEN, or set AKBUZAT_RUNTIME'
  )
}

/**
 * Parses a `{port}` or `{socket}` endpoint argument passed by Akbuzat in `argv`,
 * falling back to `AKBUZAT_PORT` or a default port for standalone local development.
 */
export function parseAppEndpoint(
  arg: string | undefined = process.argv[2],
  options: { defaultPort?: number; host?: string; env?: Record<string, string | undefined> } = {}
): AppEndpoint {
  const host = options.host ?? '127.0.0.1'
  const candidate = nonEmpty(arg)
  if (candidate) {
    if (/^\d+$/.test(candidate)) {
      const port = Number(candidate)
      if (port > 0 && port <= 65535) {
        return { type: 'tcp', host, port }
      }
      throw new AkbuzatConfigError(`Invalid port number: ${candidate}`)
    }
    return { type: 'unix', socketPath: candidate }
  }

  const envPort = readAkbuzatEnv(options.env ?? process.env).port
  if (envPort !== undefined) {
    return { type: 'tcp', host, port: envPort }
  }

  return { type: 'tcp', host, port: options.defaultPort ?? 3000 }
}

function nonEmpty(value: string | undefined): string | undefined {
  if (typeof value !== 'string') return undefined
  const trimmed = value.trim()
  return trimmed.length > 0 ? trimmed : undefined
}
