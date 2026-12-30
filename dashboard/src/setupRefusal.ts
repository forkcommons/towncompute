import { api, ApiError } from './api'
import { en } from './i18n'

/**
 * What first setup and "become a helper" say when the hub refuses. They are
 * English pages, so these words do not follow the browser's language.
 */
export async function setupRefusal(cause: unknown): Promise<string | null> {
  if (!(cause instanceof ApiError)) return null
  if (cause.status !== 403 && cause.status !== 409) return null
  try {
    // Another tab or another person may have finished it in the meantime.
    const status = await api.setupStatus()
    if (!status.needs_setup) {
      return 'This computer is set up already. Reload this page to sign in.'
    }
  } catch {
    // Say what the refusal itself says.
  }
  if (cause.status !== 403) return null
  if (cause.code === 'proxy_visitor_unknown') return en['error.proxy_visitor_unknown']
  return 'Do the first setup on the main computer itself or from a computer on the same local network.'
}
