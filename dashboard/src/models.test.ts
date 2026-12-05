import { describe, expect, it } from 'vitest'
import { downloadPercent, sameModel, starterModels } from './models'
import type { AiModel, StarterModel } from './types'

const starter: StarterModel = {
  name: 'granite4.2-3b',
  label: 'IBM Granite 4.2 3B',
  speed_quality: 'Quick answers.',
  size_bytes: 2244011552,
  sha256: 'e0'.repeat(32),
  url: 'https://huggingface.co/example/model.gguf',
  license: 'Apache-2.0',
  recommended: true,
  downloaded: false,
}

const model = (overrides: Partial<AiModel>): AiModel => ({
  id: 'phi4-mini',
  name: 'phi4-mini',
  size_bytes: 2491874624,
  downloaded: true,
  on_device: true,
  fits_hardware: true,
  in_use_for_members: false,
  ...overrides,
})

describe('sameModel', () => {
  it('ignores the latest suffix', () => {
    expect(sameModel('phi4-mini:latest', 'phi4-mini')).toBe(true)
    expect(sameModel('phi4-mini', 'gemma4:12b')).toBe(false)
  })
})

describe('starterModels', () => {
  it('offers the starter when LUCID knows no models at all', () => {
    const list = starterModels([starter], [])
    expect(list.all).toHaveLength(1)
    expect(list.all[0].downloaded).toBe(false)
    expect(list.pending.map((entry) => entry.name)).toEqual(['granite4.2-3b'])
  })

  it('marks the starter downloaded when LUCID has it on disk', () => {
    const list = starterModels(
      [starter],
      [model({ id: 'granite4.2-3b', name: 'granite4.2-3b', downloaded: true })],
    )
    expect(list.all[0].downloaded).toBe(true)
    expect(list.pending).toHaveLength(0)
  })

  it('does not count a model that is only known, not on disk', () => {
    const list = starterModels(
      [starter],
      [model({ id: 'granite4.2-3b', name: 'granite4.2-3b', downloaded: false })],
    )
    expect(list.all[0].downloaded).toBe(false)
    expect(list.pending).toHaveLength(1)
  })
})

describe('downloadPercent', () => {
  it('shows byte progress', () => {
    expect(downloadPercent({ state: 'downloading', bytes_done: 512, bytes_total: 1024 })).toBe(50)
  })

  it('caps at 100', () => {
    expect(downloadPercent({ state: 'downloading', bytes_done: 2048, bytes_total: 1024 })).toBe(100)
  })

  it('has no percentage before the total is known', () => {
    expect(downloadPercent(null)).toBeNull()
    expect(downloadPercent({ state: 'downloading', bytes_done: 10 })).toBeNull()
    expect(downloadPercent({ state: 'idle' })).toBeNull()
  })
})
