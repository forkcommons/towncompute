import { useCallback, useEffect, useRef, useState } from 'react'
import { UnauthorizedError } from './api'
import { useAuth } from './auth'

interface ApiData<T> {
  data: T | undefined
  error: string | null
  loading: boolean
  reload: () => void
}

/** Load data once on mount, route 401s to the sign-in screen, retry on demand. */
export function useApiData<T>(load: () => Promise<T>): ApiData<T> {
  const { expire } = useAuth()
  const [data, setData] = useState<T | undefined>(undefined)
  const [error, setError] = useState<string | null>(null)
  const [loading, setLoading] = useState(true)
  const generation = useRef(0)

  const reload = useCallback(() => {
    const current = ++generation.current
    setLoading(true)
    setError(null)
    load()
      .then((value) => {
        if (generation.current === current) setData(value)
      })
      .catch((cause: unknown) => {
        if (generation.current !== current) return
        if (cause instanceof UnauthorizedError) {
          expire()
          return
        }
        setError(cause instanceof Error ? cause.message : String(cause))
      })
      .finally(() => {
        if (generation.current === current) setLoading(false)
      })
  }, [load, expire])

  useEffect(() => {
    // Loading starts an external fetch; the synchronous loading flag is part of
    // that, not derived state.
    // oxlint-disable-next-line react/set-state-in-effect
    reload()
  }, [reload])

  return { data, error, loading, reload }
}
