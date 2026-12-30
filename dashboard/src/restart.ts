import type { HealthReport } from './types'

/** How a person who is not technical restarts a hub so a saved setting takes
 * effect. The hub starts again by itself on Windows, Linux and Mac. */
/** True when the hub runs an older HTTPS choice than the one saved. */
export function restartPending(report: HealthReport): boolean {
  return report.parts.some(
    (part) => part.key === 'https' && part.message.startsWith('New HTTPS settings are saved'),
  )
}

export const RESTART_HOW =
  'Restart the computer that runs TownCompute (the hub). TownCompute starts again by itself.'
