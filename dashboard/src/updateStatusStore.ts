import type { UpdateStatus } from './types'

/**
 * The last update status the dashboard received. Settings > Updates and the
 * "Update available" menu link both write and read it, so the link changes in
 * the same moment as the page and never shows an older answer.
 */
let current: UpdateStatus | null = null
const listeners = new Set<() => void>()

export function sharedUpdateStatus(): UpdateStatus | null {
  return current
}

export function shareUpdateStatus(status: UpdateStatus): void {
  current = status
  for (const listener of listeners) listener()
}

export function onSharedUpdateStatus(listener: () => void): () => void {
  listeners.add(listener)
  return () => {
    listeners.delete(listener)
  }
}
