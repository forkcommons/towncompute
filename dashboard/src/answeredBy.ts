import type { en } from './i18n'

type AnsweredByKey = Extract<keyof typeof en, `chat.answered${string}`>

/** Where one answer came from, as the service reported it. */
export interface AnswerSource {
  servedBy: string
  providerKind: string
  routedVia: string | null
}

/**
 * The sentence that says who answered: this organization's computers, a
 * computer in the group, or the named backup provider. The chat page and the
 * setup wizard both use it, so they always say the same thing.
 */
export function answeredByText(
  t: (key: AnsweredByKey, vars?: Record<string, string>) => string,
  source: AnswerSource,
): string {
  if (source.providerKind === 'lucid' || source.providerKind === 'strata') {
    return source.routedVia === 'peer' || source.routedVia === 'coop'
      ? t('chat.answeredPeer')
      : t('chat.answeredLocal')
  }
  return t('chat.answeredBackup', { name: source.servedBy })
}
