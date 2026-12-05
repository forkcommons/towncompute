// Where the source for the two programs a member runs can be found.
//
// AGPL asks that people who use TownCompute can find the source of everything
// it ships. TownCompute's own source is a fixed address; LUCID is a pinned fork
// commit, so its address is built from `deploy/third-party.lock` at build time
// (see vite.config.ts) rather than written down twice.

export const TOWNCOMPUTE_SOURCE = 'https://github.com/forkcommons/towncompute'

/** Read `lucid_commit = "..."` from the text of `deploy/third-party.lock`. */
export function parseLucidCommit(lock: string): string | null {
  const match = /^\s*lucid_commit\s*=\s*"([^"]+)"/m.exec(lock)
  return match ? match[1] : null
}

/** The exact LUCID source tree the installers download, for one pinned commit. */
export function lucidSourceUrl(commit: string): string {
  return `https://github.com/scottconverse/phase/tree/towncompute-pin-${commit}`
}
