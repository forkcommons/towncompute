/* oxlint-disable react/only-export-components -- context module exports its hook */
import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useState,
} from 'react'
import type { ReactNode } from 'react'
import { api, UnauthorizedError } from './api'
import type { Me } from './types'

interface AuthValue {
  /** `undefined` while the session is being checked, `null` when signed out. */
  me: Me | null | undefined
  signIn: (email: string, password: string) => Promise<void>
  signOut: () => Promise<void>
  /** Drop the local session after a 401 from any screen. */
  expire: () => void
}

const AuthContext = createContext<AuthValue | null>(null)

export function AuthProvider({ children }: { children: ReactNode }) {
  // On the sign-in page there is nothing to check yet; probing /auth/me would
  // only produce an expected 401 in the browser console.
  const [me, setMe] = useState<Me | null | undefined>(() =>
    window.location.pathname === '/signin' ? null : undefined,
  )

  useEffect(() => {
    if (window.location.pathname === '/signin') return
    let live = true
    api
      .me()
      .then((user) => {
        if (live) setMe(user)
      })
      .catch((error: unknown) => {
        if (live && error instanceof UnauthorizedError) setMe(null)
        else if (live) setMe(null)
      })
    return () => {
      live = false
    }
  }, [])

  const signIn = useCallback(async (email: string, password: string) => {
    const user = await api.login(email, password)
    setMe(user)
  }, [])

  const signOut = useCallback(async () => {
    try {
      await api.logout()
    } finally {
      setMe(null)
    }
  }, [])

  const expire = useCallback(() => setMe(null), [])

  const value = useMemo(
    () => ({ me, signIn, signOut, expire }),
    [me, signIn, signOut, expire],
  )

  return <AuthContext.Provider value={value}>{children}</AuthContext.Provider>
}

export function useAuth(): AuthValue {
  const value = useContext(AuthContext)
  if (!value) throw new Error('useAuth outside AuthProvider')
  return value
}
