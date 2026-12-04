import type { OverflowKind, OverflowProvider } from './types'

export interface KindInfo {
  value: OverflowKind
  label: string
  help: string
  keyRequired: boolean
  modelLabel: string
}

export const COOP_MODELS = [
  'deepseek-flash-green',
  'glm-flash-green',
  'deepseek-flash-tee',
  'glm-tee',
]

export const KINDS: KindInfo[] = [
  {
    value: 'coop',
    label: 'Inference Co-op',
    help: 'The co-op gateway. Chats go here only when the computers here cannot answer.',
    keyRequired: true,
    modelLabel: 'Model',
  },
  {
    value: 'ollama',
    label: 'Ollama',
    help: 'A local Ollama server or Ollama Cloud. A key is optional locally.',
    keyRequired: false,
    modelLabel: 'Model',
  },
  {
    value: 'openai_compatible',
    label: 'Another AI service',
    help: 'For LM Studio, vLLM or llama.cpp. The service must speak the OpenAI API.',
    keyRequired: false,
    modelLabel: 'Model',
  },
  {
    value: 'azure_openai',
    label: 'Azure OpenAI',
    help: 'Azure OpenAI or Azure Government; the model is the deployment name.',
    keyRequired: true,
    modelLabel: 'Deployment',
  },
]

export function kindInfo(kind: OverflowKind): KindInfo {
  return KINDS.find((entry) => entry.value === kind) ?? KINDS[0]
}

export interface Draft {
  kind: OverflowKind
  label: string
  base_url: string
  model: string
  api_version: string
  enabled: boolean
  api_key: string
}

/** Type defaults fill the panel so nobody has to remember an address. */
export function defaultsForKind(kind: OverflowKind): Partial<Draft> {
  switch (kind) {
    case 'coop':
      return {
        label: 'Inference Co-op',
        base_url: 'https://gateway.inference.coop/v1',
        model: COOP_MODELS[0],
        api_version: '',
      }
    case 'ollama':
      return {
        label: 'Ollama',
        base_url: 'http://127.0.0.1:11434',
        model: '',
        api_version: '',
      }
    case 'openai_compatible':
      return { base_url: '', model: '', api_version: '' }
    case 'azure_openai':
      return { base_url: '', model: '', api_version: '2024-10-21' }
  }
}

export function emptyDraft(kind: OverflowKind = 'coop'): Draft {
  return {
    kind,
    label: '',
    base_url: '',
    model: '',
    api_version: '',
    enabled: false,
    api_key: '',
    ...defaultsForKind(kind),
  }
}

export function draftFrom(provider: OverflowProvider): Draft {
  return {
    kind: provider.kind,
    label: provider.label,
    base_url: provider.base_url,
    model: provider.model,
    api_version: provider.api_version ?? '',
    enabled: provider.enabled,
    api_key: '',
  }
}

export function keyRequiredFor(kind: OverflowKind): boolean {
  return kindInfo(kind).keyRequired
}

/** A short, plain status for a provider row. */
export function providerStatus(
  provider: OverflowProvider,
  testedOk: boolean | undefined,
): { tone: 'ready' | 'warn' | 'off' | 'danger'; label: string } {
  if (!provider.enabled) return { tone: 'off', label: 'Off' }
  if (keyRequiredFor(provider.kind) && !provider.key_set) {
    return { tone: 'warn', label: 'Needs key' }
  }
  if (testedOk === false) return { tone: 'danger', label: 'Test failed' }
  return { tone: 'ready', label: 'Ready' }
}
