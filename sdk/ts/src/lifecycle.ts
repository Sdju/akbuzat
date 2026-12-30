import type { RpcTransport } from './transport.ts'
import type { HoldOptions, LeaseGrant } from './types.ts'

export interface Lease extends AsyncDisposable {
  readonly id: string
  readonly ttl: number
  readonly reason: string
  readonly app?: string
  readonly signal: AbortSignal
  readonly released: boolean
  renew(): Promise<LeaseGrant>
  release(): Promise<void>
}

export async function createLease(
  transport: RpcTransport,
  reason: string,
  options: HoldOptions = {}
): Promise<Lease> {
  const ttl = options.ttl ?? 60
  const holdParams: Record<string, unknown> = { reason, ttl }
  if (options.preventSleep) holdParams.preventSleep = true
  if (options.app !== undefined) holdParams.app = options.app

  const grant = await transport.rpc<LeaseGrant>('lifecycle.hold', holdParams)
  const leaseParams: Record<string, unknown> = { id: grant.id }
  if (options.app !== undefined) leaseParams.app = options.app

  const controller = new AbortController()
  let timer: ReturnType<typeof setTimeout> | null = null
  let isReleased = false

  const clearTimer = () => {
    if (timer !== null) {
      clearTimeout(timer)
      timer = null
    }
  }

  const schedule = () => {
    clearTimer()
    timer = setTimeout(async () => {
      if (isReleased) return
      try {
        await transport.rpc<LeaseGrant>('lifecycle.renew', leaseParams)
        if (!isReleased) schedule()
      } catch (err) {
        if (!isReleased) {
          options.onRenewError?.(err)
          controller.abort(err)
        }
      }
    }, Math.max(100, Math.floor(grant.ttl * 333)))
    const maybeTimer = timer as unknown as { unref?: () => void }
    maybeTimer.unref?.()
  }

  schedule()

  const release = async () => {
    if (isReleased) return
    isReleased = true
    clearTimer()
    await transport.rpc<boolean>('lifecycle.release', leaseParams)
  }

  const renew = async () => {
    const renewed = await transport.rpc<LeaseGrant>('lifecycle.renew', leaseParams)
    if (!isReleased) schedule()
    return renewed
  }

  return {
    id: grant.id,
    ttl: grant.ttl,
    reason,
    app: options.app,
    signal: controller.signal,
    get released() {
      return isReleased
    },
    renew,
    release,
    async [Symbol.asyncDispose]() {
      await release()
    },
  }
}
