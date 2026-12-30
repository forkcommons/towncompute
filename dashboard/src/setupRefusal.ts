import { ApiError } from './api'
import type { MessageKey } from './i18n'

/** What first setup and "become a helper" say when the hub refuses the visitor. */
export function setupRefusal(
  cause: unknown,
  t: (key: MessageKey) => string,
): string | null {
  if (!(cause instanceof ApiError) || cause.status !== 403) return null
  if (cause.code === 'proxy_visitor_unknown') return t('error.proxy_visitor_unknown')
  return 'Do the first setup on the main computer itself or from a computer on the same local network.'
}
