import { readFile } from 'node:fs/promises'
import type { TrayAction, TrayIcon, TrayMenuItem } from './types.ts'

/**
 * Loads a local PNG file and encodes it as a `{ pngBase64 }` `TrayIcon` payload.
 */
export async function trayIconFromPngFile(filePath: string): Promise<{ pngBase64: string }> {
  const bytes = await readFile(filePath)
  return { pngBase64: bytes.toString('base64') }
}

/**
 * Creates a tray icon referencing a PNG buffer directly.
 */
export function trayIconFromPngBuffer(bytes: Uint8Array): { pngBase64: string } {
  return { pngBase64: Buffer.from(bytes).toString('base64') }
}

/**
 * Creates a system theme icon reference (`{ name }`).
 */
export function trayIconName(name: string): TrayIcon {
  return { name }
}

/**
 * Creates a tray menu separator item.
 */
export function traySeparator(): TrayMenuItem {
  return { separator: true }
}

/**
 * Creates a tray menu entry with clean defaults.
 */
export function trayItem(
  id: string,
  label: string,
  options: {
    enabled?: boolean
    checked?: boolean
    action?: TrayAction
    items?: TrayMenuItem[]
  } = {}
): TrayMenuItem {
  return {
    id,
    label,
    ...options,
  }
}

export const trayActions = {
  openUrl: (path = '/'): TrayAction => ({ type: 'open_url', path }),
  openWindow: (path = '/'): TrayAction => ({ type: 'open_window', path }),
  appStart: (): TrayAction => ({ type: 'app_start' }),
  appStop: (): TrayAction => ({ type: 'app_stop' }),
  appRestart: (): TrayAction => ({ type: 'app_restart' }),
  event: (id: string, data?: unknown): TrayAction =>
    data === undefined ? { type: 'event', id } : { type: 'event', id, data },
} as const
