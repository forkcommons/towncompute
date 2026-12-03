import type { OverflowKind, OverflowProvider } from './types'

export interface KindInfo {
  value: OverflowKind
  label: string
  help: string
  keyRequired: boolean
  modelLabel: string
}

export const KINDS: KindInfo[] = [
  {
    value: 'coop',
    label: 'Inference Co-op',
    help: 'Co-op member gateway; requests go here only when LUCID cannot answer.',
    keyRequired: true,
    modelLabel: 'Model',
  },
  {
    value: 'ollama',
    label: 'Ollama',
    help: 'Local Ollama or Ollama Cloud; the key is optional for a local server.',
    keyRequired: false,
    modelLabel: 'Model',
  },
  {
    value: 'openai_compatible',
    label: 'OpenAI-compatible',
    help: 'LM Studio, vLLM or llama.cpp server with an OpenAI-compatible API.',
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

export function emptyDraft(): Draft {
  return {
    kind: 'coop',
    label: '',
    base_url: '',
    model: '',
    api_version: '',
    enabled: false,
    api_key: '',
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
