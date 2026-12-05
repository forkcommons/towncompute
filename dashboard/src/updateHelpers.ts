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
