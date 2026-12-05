import { describe, expect, it } from 'vitest'
import { bigModels, engineHelp, engineLine, strataFormValid } from './strata'
import type { StrataSettings, StrataStatus } from './types'

function settings(overrides: Partial<StrataSettings> = {}): StrataSettings {
  return {
    enabled: true,
    base_url: 'http://127.0.0.1:18191',
    key_set: false,
    key_last4: null,
    reasoning_budget_tokens: 512,
    stall_timeout_seconds: 120,
    queue_limit: 4,
    status: { running: false, model: null, models: [] },
    ...overrides,
  }
}

function status(overrides: Partial<StrataStatus> = {}): StrataStatus {
  return { running: true, model: 'qwen3.8-flash-next-iq3_s', models: [], ...overrides }
}

describe('Strata engine card', () => {
  it('names the model when Strata is running', () => {
    expect(engineLine(settings(), status())).toBe(
      'Running (qwen3.8-flash-next-iq3_s)',
    )
    expect(engineLine(settings(), status({ model: null }))).toBe('Running')
  })

  it('uses plain words when the engine is down or not set up', () => {
    expect(engineLine(settings(), { running: false, model: null, models: [] })).toBe(
      'Not running',
    )
    expect(engineLine(settings({ enabled: false }), null)).toBe('Not set up')
    expect(engineHelp(settings({ enabled: false }), null)).toContain('turn it on')
    expect(engineHelp(settings(), { running: false, model: null, models: [] })).toBe(
      'Start Strata on this computer, then press Check again.',
    )
  })

  it('lists only the big models Strata contributes', () => {
    const models = [
      { id: 'phi4-mini', engine: undefined },
      { id: 'qwen-big', engine: 'strata' as const },
    ]
    expect(bigModels(models).map((model) => model.id)).toEqual(['qwen-big'])
  })
})

describe('Strata settings form', () => {
  const valid = {
    base_url: 'http://127.0.0.1:18191',
    reasoning_budget_tokens: 512,
    stall_timeout_seconds: 120,
    queue_limit: 4,
  }

  it('accepts the documented defaults', () => {
    expect(strataFormValid(valid)).toBe(true)
    expect(strataFormValid({ ...valid, reasoning_budget_tokens: 0 })).toBe(true)
    expect(strataFormValid({ ...valid, queue_limit: 0 })).toBe(true)
  })

  it('refuses an empty address or values outside the service ranges', () => {
    expect(strataFormValid({ ...valid, base_url: '   ' })).toBe(false)
    expect(strataFormValid({ ...valid, reasoning_budget_tokens: 16385 })).toBe(false)
    expect(strataFormValid({ ...valid, stall_timeout_seconds: 4 })).toBe(false)
    expect(strataFormValid({ ...valid, queue_limit: 33 })).toBe(false)
    expect(strataFormValid({ ...valid, queue_limit: Number.NaN })).toBe(false)
  })
})
