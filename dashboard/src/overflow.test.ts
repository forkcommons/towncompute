import { describe, expect, it } from 'vitest'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { OverflowForm } from './OverflowProviders'
import { draftFrom, emptyDraft, type Draft } from './overflowKinds'
import type { OverflowKind, OverflowProvider } from './types'

const save = async () => {}

function render(kind: OverflowKind, editing: OverflowProvider | null = null) {
  const initial: Draft = { ...emptyDraft(), kind }
  return renderToStaticMarkup(
    createElement(OverflowForm, { initial, editing, busy: false, save }),
  )
}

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

describe('overflow provider form', () => {
  it('shows co-op fields with a required key', () => {
    const html = render('coop')
    expect(html).toContain('Inference Co-op')
    expect(html).toContain('>Model<')
    expect(html).toContain('>API key<')
    expect(html).toContain('No key set')
    expect(html).not.toContain('API version')
  })

  it('marks the Ollama key optional and needs no key status', () => {
    const html = render('ollama')
    expect(html).toContain('API key (optional)')
    expect(html).toContain('No key needed')
    expect(html).toContain('http://127.0.0.1:11434')
  })

  it('marks the OpenAI-compatible key optional', () => {
    const html = render('openai_compatible')
    expect(html).toContain('API key (optional)')
    expect(html).toContain('No key needed')
  })

  it('calls the Azure model a deployment and asks for the API version', () => {
    const html = render('azure_openai')
    expect(html).toContain('>Deployment<')
    expect(html).toContain('API version')
    expect(html).toContain('>API key<')
  })

  it('says a stored key is set without echoing it', () => {
    const html = renderToStaticMarkup(
      createElement(OverflowForm, {
        initial: draftFrom(provider),
        editing: provider,
        busy: false,
        save,
      }),
    )
    expect(html).toContain('Key set (…9876)')
    expect(html).toContain('type="password"')
    expect(html).toContain('value=""')
    expect(html).not.toContain('sk-')
  })
})
