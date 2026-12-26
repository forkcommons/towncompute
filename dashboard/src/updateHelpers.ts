import type { UpdateStatus } from './types'

/** The plain sentence under "Check for updates". */
export function updateStateText(status: UpdateStatus): string {
  switch (status.state) {
    case 'up_to_date':
      return 'Up to date'
    case 'available':
      return status.latest_version
        ? `Version ${status.latest_version} is available`
        : 'An update is available'
    case 'no_releases':
      return 'No releases are published yet'
    case 'error':
      return 'The update check did not finish'
    default:
      return 'Not checked yet'
  }
}

/** The small admins-only notice above the pages, or null for none. */
export function updateNotice(status: UpdateStatus): string | null {
  if (!status.check_enabled || status.state !== 'available') return null
  return status.latest_version
    ? `Update available: version ${status.latest_version}`
    : 'Update available'
}

/** The exact warning staff accept before the installer runs. */
export function installWarning(): string {
  return "TownCompute will stop for about a minute while it updates. Members' chats in progress will stop."
}

export function lastCheckedText(value: string | null): string {
  if (!value) return 'Not checked yet'
  const date = new Date(value)
  if (Number.isNaN(date.getTime())) return 'Not checked yet'
  return `Checked ${date.toLocaleString()}`
}

/**
 * The plain sentence about an install that staff started on Linux or macOS,
 * or null when there is nothing to say. A finished install is shown only when
 * the running version is the one it installed.
 */
export function installProgressText(status: UpdateStatus): string | null {
  const progress = status.install_progress
  if (!progress) return null
  switch (progress.state) {
    case 'waiting':
    case 'running':
    case 'failed':
      return progress.message
    case 'done':
      return progress.version && progress.version === status.current_version
        ? progress.message
        : null
    default:
      return null
  }
}

/**
 * True when an update that was started from version `from` has ended. Linux and
 * macOS report how the install goes (`byProgress`). Windows and an update by
 * hand report nothing, so there only a new running version says it.
 */
export function updateEnded(
  status: UpdateStatus,
  from: string,
  byProgress: boolean,
): boolean {
  if (installInProgress(status)) return false
  return (
    status.current_version !== from ||
    (byProgress && Boolean(status.install_progress))
  )
}

/** True while an install started from the dashboard has not finished. */
export function installInProgress(status: UpdateStatus): boolean {
  const state = status.install_progress?.state
  return state === 'waiting' || state === 'running'
}
