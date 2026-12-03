import { describe, expect, it } from 'vitest'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { CoopForm } from './SettingsCoop'
import type { CoopSettings, CoopTestResult } from './types'

const settings: CoopSettings = {
  base_url: 'https://gateway.inference.coop/v1',
  model: 'deepseek-flash-green',
  enabled: false,
  key_set: true,
  key_last4: '1234',
  models: ['deepseek-flash-green', 'glm-flash-green'],
  updated_at: null,
}

const save = async (update: unknown) => update as CoopSettings
const test = async () => ({ ok: true }) as CoopTestResult

describe('co-op settings form', () => {
  it('says a key is set without echoing the key', () => {
    const html = renderToStaticMarkup(
      createElement(CoopForm, { settings, save, test }),
    )
    expect(html).toContain('Key set (…1234)')
    expect(html).toContain('type="password"')
    // The key field starts empty; no key material is rendered anywhere.
    expect(html).toContain('value=""')
    expect(html).not.toContain('sk-')
  })

  it('says no key is set when none is stored', () => {
    const html = renderToStaticMarkup(
      createElement(CoopForm, {
        settings: { ...settings, key_set: false, key_last4: null },
        save,
        test,
      }),
    )
    expect(html).toContain('No key set')
    expect(html).not.toContain('Key set (')
  })
})
