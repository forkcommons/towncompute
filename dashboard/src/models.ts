import type { AiModel, DownloadProgress, LucidModel, StarterModel } from './types'

export const LOST_DOWNLOAD =
  'TownCompute stopped answering, so the download\u2019s progress is unknown. Reload this page to see it.'

/** The hub says `idle` for a download this page is waiting for. */
export const DOWNLOAD_INTERRUPTED =
  'The download was interrupted, probably because TownCompute restarted. Press Download to try again.'

/** Same model name with or without a `:latest` suffix. */
export function sameModel(a: string, b: string): boolean {
  return a.replace(/:latest$/, '') === b.replace(/:latest$/, '')
}

export interface StarterList {
  /** The lock entries, with the downloaded state filled in from LUCID. */
  all: StarterModel[]
  /** Lock entries that are not on this computer yet. */
  pending: StarterModel[]
}

/**
 * Combine the service's `models.lock` entries with LUCID's model list, so the
 * starter models show even when LUCID knows no models at all.
 */
export function starterModels(starters: StarterModel[], models: AiModel[]): StarterList {
  const all = starters.map((starter) => ({
    ...starter,
    downloaded:
      starter.downloaded ||
      models.some(
        (model) =>
          model.downloaded &&
          (sameModel(model.name, starter.name) || sameModel(model.id, starter.name)),
      ),
  }))
  return { all, pending: all.filter((starter) => !starter.downloaded) }
}

/** The Ollama or LM Studio folder a model was found in, when LUCID has not
 * imported it yet. `null` for a model that is not on this computer. */
export function onDiskSource(model: LucidModel): 'ollama' | 'lmstudio' | null {
  if (model.downloaded || !model.local_path) return null
  const source = (model.source ?? '').toLowerCase()
  return source === 'ollama' || source === 'lmstudio' ? source : null
}

/** Byte progress as a whole percentage, or null when the total is unknown. */
export function downloadPercent(
  progress: DownloadProgress | null | undefined,
): number | null {
  const total = progress?.bytes_total
  if (!total || total <= 0) return null
  return Math.min(100, Math.round(((progress.bytes_done ?? 0) / total) * 100))
}
