import { describe, expect, it } from 'vitest'
import {
  COOP_MODELS,
  defaultsForKind,
  draftFrom,
  keyRequiredFor,
  providerStatus,
} from './overflowKinds'
import type { OverflowProvider } from './types'

const provider: OverflowProvider = {
  id: 'p1',
  kind: 'coop',
  label: 'Inference Co-op',
  base_url: 'https://gateway.inference.coop/v1',
  model: 'deepseek-flash-green',
  api_version: null,
  enabled: true,
  priority: 1,
  key_set: true,
  key_last4: '9876',
  litellm_model_name: 'coop-overflow',
  updated_at: null,
}

describe('provider defaults', () => {
  it('fills the co-op address and a model choice', () => {
    expect(defaultsForKind('coop')).toMatchObject({
      label: 'Inference Co-op',
      base_url: 'https://gateway.inference.coop/v1',
      model: COOP_MODELS[0],
    })
    expect(COOP_MODELS).toContain('deepseek-flash-green')
  })

  it('fills the local Ollama address and only needs a key for co-op and Azure', () => {
    expect(defaultsForKind('ollama')).toMatchObject({
      base_url: 'http://127.0.0.1:11434',
    })
    expect(keyRequiredFor('coop')).toBe(true)
    expect(keyRequiredFor('azure_openai')).toBe(true)
    expect(keyRequiredFor('ollama')).toBe(false)
    expect(keyRequiredFor('openai_compatible')).toBe(false)
  })

  it('never copies a stored key into the draft', () => {
    expect(draftFrom(provider).api_key).toBe('')
  })
})

describe('provider status', () => {
  it('is ready when enabled with a key', () => {
    expect(providerStatus(provider, undefined)).toEqual({
      tone: 'ready',
      label: 'Ready',
    })
  })

  it('needs a key when a required key is missing', () => {
    expect(providerStatus({ ...provider, key_set: false }, undefined)).toEqual({
      tone: 'warn',
      label: 'Needs key',
    })
  })

  it('is off when disabled even if tested', () => {
    expect(providerStatus({ ...provider, enabled: false }, true)).toEqual({
      tone: 'off',
      label: 'Off',
    })
  })

  it('says test failed after a failed test', () => {
    expect(providerStatus(provider, false)).toEqual({
      tone: 'danger',
      label: 'Test failed',
    })
  })
})
