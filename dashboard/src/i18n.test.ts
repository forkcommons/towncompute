import { describe, expect, it } from 'vitest'
import { en, es, resolveLanguage } from './i18n'

describe('i18n dictionary', () => {
  it('has every English key in Spanish and no extra keys', () => {
    const missing = Object.keys(en).filter((key) => !(key in es))
    expect(missing, `keys missing from es: ${missing.join(', ')}`).toEqual([])
    const extra = Object.keys(es).filter((key) => !(key in en))
    expect(extra, `keys only in es: ${extra.join(', ')}`).toEqual([])
  })

  it('has no empty translations', () => {
    for (const [key, value] of Object.entries(en)) {
      expect(value.trim(), `en.${key}`).not.toBe('')
    }
    for (const [key, value] of Object.entries(es)) {
      expect(value.trim(), `es.${key}`).not.toBe('')
    }
  })

  it('calls the member balance credits, not questions', () => {
    expect(en['chat.balance']).toContain('credits')
    expect(en['chat.balance']).not.toContain('asks')
    expect(en['chat.balanceStaff']).toContain('credits')
    expect(en['chat.balanceStaff']).not.toContain('asks')
    expect(en['chat.balanceHelp']).toContain('1 credit = 1 cent')
    expect(es['chat.balance']).toContain('créditos')
    expect(es['chat.balance']).not.toContain('preguntas')
    expect(es['chat.balanceStaff']).toContain('créditos')
    expect(es['chat.balanceStaff']).not.toContain('preguntas')
    expect(es['chat.balanceHelp']).toContain('1 crédito = 1 centavo')
  })

  it('says in both languages that a guest has too many questions open', () => {
    expect(en).toHaveProperty(['error.guest_busy'], 'Wait until your other questions are answered, then ask again.')
    expect(es).toHaveProperty(['error.guest_busy'], 'Espera a que se respondan tus otras preguntas y vuelve a preguntar.')
  })

  it('has the waiting-for-a-slot text in both languages', () => {
    expect(en['chat.waitingForSlot']).toContain('Waiting')
    expect(es['chat.waitingForSlot']).toContain('Esperando')
  })

  it('has a message for every stable service error code', () => {
    const codes = [
      'notice_required',
      'account_paused',
      'allowance_exceeded',
      'guest_limit',
      'guest_busy',
      'ai_busy',
      'ai_not_configured',
      'ai_error',
      'local_only',
      'wrong_password',
      'chat_key_required',
      'chat_key_exists',
      'chat_key_changed',
      'chat_read_only',
      'signed_in_changed',
      'chat_too_long',
      'chat_lock_failed',
      'too_many_attempts',
      'two_step_setup_required',
      'allowance_unavailable',
      'two_step_check_failed',
    ]
    for (const code of codes) {
      expect(en[`error.${code}` as keyof typeof en], `en error.${code}`).toBeTruthy()
      expect(es[`error.${code}` as keyof typeof es], `es error.${code}`).toBeTruthy()
    }
  })
})

describe('service error codes', () => {
  const sources = import.meta.glob<string>('../../service/src/**/*.rs', {
    query: '?raw',
    import: 'default',
    eager: true,
  })
  // Staff screens (English only) show the service's own sentence for these,
  // and the pages never send a request that gets confirm_required.
  const shownAsSent = ['confirm_required', 'count_changed', 'download_busy', 'rebalance_not_available']
  const patterns = [
    /code: "([a-z0-9_]+)"/g,
    /"code"\s*:\s*"([a-z0-9_]+)"/g,
    /error_response_code\w*\(\s*[^,]+,\s*(?:"(?:[^"\\]|\\.)*"|[^,"]+),\s*"([a-z0-9_]+)"/g,
  ]
  const codes = new Set(
    Object.values(sources).flatMap((source) =>
      patterns.flatMap((pattern) => [...source.matchAll(pattern)].map((match) => match[1])),
    ),
  )

  it('are all read from the service sources', () => {
    expect(codes.size).toBeGreaterThan(20)
    expect([...codes]).toContain('guest_busy')
  })

  it('each have a text in both languages', () => {
    const without = [...codes]
      .filter((code) => !shownAsSent.includes(code))
      .filter((code) => !(`error.${code}` in en) || !(`error.${code}` in es))
    expect(without.sort()).toEqual([])
  })
})

describe('language choice order', () => {
  it('prefers a saved choice', () => {
    expect(resolveLanguage('es', 'en-US')).toBe('es')
    expect(resolveLanguage('en', 'es-ES')).toBe('en')
  })

  it('falls back to the browser language, then English', () => {
    expect(resolveLanguage(null, 'es-ES')).toBe('es')
    expect(resolveLanguage(null, 'es')).toBe('es')
    expect(resolveLanguage(undefined, 'es-MX')).toBe('es')
    expect(resolveLanguage(null, 'en-GB')).toBe('en')
    expect(resolveLanguage(null, 'fr-FR')).toBe('en')
    expect(resolveLanguage(null, null)).toBe('en')
  })

  it('ignores an unknown saved value', () => {
    expect(resolveLanguage('de', 'es-ES')).toBe('es')
  })
  it('speaks to members as tú in every error text', () => {
    for (const [key, text] of Object.entries(es)) {
      if (key.startsWith('error.')) expect(text, key).not.toMatch(/\busted\b|\bIntente\b|revisar su\b/i)
    }
  })
})
