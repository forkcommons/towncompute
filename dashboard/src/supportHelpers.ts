/** The file name from a Content-Disposition header. */
export function bundleFileName(disposition: string | null): string {
  const match = /filename="?([^";]+)"?/.exec(disposition ?? '')
  return match ? match[1] : 'towncompute-support.tar.gz'
}

/** What the bundle holds, in the words the Support screen uses. */
export const SUPPORT_INCLUDES = [
  'TownCompute version and the AI engine build',
  'The hardware check made at install time',
  'Status output and the System status report',
  'The last 500 lines of the service, supervisor and AI engine logs',
  'Organization settings with every secret removed',
]

/** What is removed before the bundle is made. */
export const SUPPORT_REMOVED = [
  'Passwords, API keys and tokens',
  'The encryption key and SMTP password',
  'Join codes and session ids',
  "Members' email addresses (shown as member-1, member-2, ...)",
  'Chats and personal records are never collected',
]

/** Save a downloaded blob under the name the service chose. */
export function saveBundle(blob: Blob, filename: string): void {
  const url = URL.createObjectURL(blob)
  const link = document.createElement('a')
  link.href = url
  link.download = filename
  document.body.appendChild(link)
  link.click()
  link.remove()
  // Give the browser a moment to start the download before freeing it.
  window.setTimeout(() => URL.revokeObjectURL(url), 1000)
}
