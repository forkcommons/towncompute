import { describe, expect, it } from 'vitest'

import lock from '../../deploy/third-party.lock?raw'
import {
  TOWNCOMPUTE_SOURCE,
  lucidSourceUrl,
  parseLucidCommit,
} from './sourceLinks'

describe('source links', () => {
  it('reads the pinned LUCID commit from the third-party lock', () => {
    expect(parseLucidCommit(lock)).toBe('28f6872')
  })

  it('links to the exact LUCID source tree that ships', () => {
    const commit = parseLucidCommit(lock)
    expect(commit).not.toBeNull()
    expect(lucidSourceUrl(commit as string)).toBe(
      'https://github.com/scottconverse/phase/tree/towncompute-pin-28f6872',
    )
  })

  it('gives the footer the same LUCID address the lock file pins', () => {
    // A hard-coded address: comparing against lucidSourceUrl(commit) would
    // only prove the build wires one expression to itself.
    expect(import.meta.env.VITE_LUCID_SOURCE_URL).toBe(
      'https://github.com/scottconverse/phase/tree/towncompute-pin-28f6872',
    )
  })

  it('keeps TownCompute pointed at its own source', () => {
    expect(TOWNCOMPUTE_SOURCE).toBe('https://github.com/forkcommons/towncompute')
  })
})
