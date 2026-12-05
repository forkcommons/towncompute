import { join } from 'node:path'

/**
 * Where a spec writes its screenshots.
 *
 * On the coordinator's PC this keeps the familiar `C:/dev/phase-logs` folders.
 * CI sets `TC_E2E_SCREENSHOT_DIR` to a temp folder, so a Linux runner does not
 * create a `C:` directory inside the checkout.
 */
export function screens(name: string): string {
  const root = process.env.TC_E2E_SCREENSHOT_DIR
  return root ? join(root, name) : `C:/dev/phase-logs/${name}`
}
