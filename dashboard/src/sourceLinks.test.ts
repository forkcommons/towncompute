import { describe, expect, it } from 'vitest'

import lock from '../../deploy/third-party.lock?raw'
import {
  TOWNCOMPUTE_SOURCE,
  lucidSourceUrl,
  parseLucidCommit,
} from './sourceLinks'

describe('source links', () => {
  // Read the pin from the lock rather than writing it here, so re-pinning the
  // third-party release does not require editing this test.
  const commit = parseLucidCommit(lock)

  it('reads the pinned LUCID commit from the third-party lock', () => {
    expect(commit).toMatch(/^[0-9a-f]{7,40}$/)
  })

  it('links to the exact LUCID source tree that ships', () => {
    expect(commit).not.toBeNull()
    expect(lucidSourceUrl(commit as string)).toBe(
      `https://github.com/scottconverse/phase/tree/towncompute-pin-${commit}`,
    )
  })

  it('gives the footer the same LUCID address the lock file pins', () => {
    // The build injects this from deploy/third-party.lock (vite.config.ts), so
    // the footer cannot drift from the commit the installers download.
    expect(import.meta.env.VITE_LUCID_SOURCE_URL).toBe(
      `https://github.com/scottconverse/phase/tree/towncompute-pin-${commit}`,
    )
  })

  it('keeps TownCompute pointed at its own source', () => {
    expect(TOWNCOMPUTE_SOURCE).toBe('https://github.com/forkcommons/towncompute')
  })
})
