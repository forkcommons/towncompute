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
import { api } from './api'
import { isTwoStepChallenge } from './types'
import type { LoginResult, Me, SetupStatus } from './types'

interface AuthValue {
  /** `undefined` while the session is being checked, `null` when signed out. */
  me: Me | null | undefined
  setup: SetupStatus | null
  ready: boolean
  /** Password step. A staff member with two-step sign-in gets a challenge
   * back instead of a session. */
  signIn: (email: string, password: string) => Promise<LoginResult>
  /** Second step: the six-digit code or a recovery code. */
  finishTwoStep: (challenge: string, code: string) => Promise<Me>
  signOut: () => Promise<void>
  /** Re-read the session after a sign-in performed outside this context. */
  refresh: () => Promise<void>
  completeSetup: (input: {
    org_name: string
    name: string
    email: string
    password: string
  }) => Promise<void>
  acceptInvite: (token: string, name: string, password: string) => Promise<void>
  acceptMemberInvite: (token: string, name: string, password: string) => Promise<void>
  /** Drop the local session after a 401 from any screen. */
  expire: () => void
}

const AuthContext = createContext<AuthValue | null>(null)

export function AuthProvider({ children }: { children: ReactNode }) {
  const [me, setMe] = useState<Me | null | undefined>(undefined)
  const [setup, setSetup] = useState<SetupStatus | null>(null)
  const [ready, setReady] = useState(false)

  useEffect(() => {
    let live = true
    // The sign-in, setup and invite screens have no session yet; asking for
    // /auth/me there would only log an expected 401.
    const path = window.location.pathname
    const isAuthScreen =
      /^\/(signin|accept-invite|accept-member-invite|reset-password)(\/|$)/.test(
        path,
      ) || /^\/guest\//.test(path)

    api
      .setupStatus()
      .then(async (status) => {
        if (!live) return
        setSetup(status)
        if (status.needs_setup || isAuthScreen) {
          setMe(null)
          setReady(true)
          return
        }
        try {
          const user = await api.me()
          if (live) setMe(user)
        } catch {
          if (live) setMe(null)
        } finally {
          if (live) setReady(true)
        }
      })
      .catch(() => {
        if (!live) return
        setSetup({ needs_setup: false, org_name: 'TownCompute' })
        setMe(null)
        setReady(true)
      })

    return () => {
      live = false
    }
  }, [])

  const signIn = useCallback(async (email: string, password: string) => {
    const result = await api.login(email, password)
    if (!isTwoStepChallenge(result)) setMe(result)
    return result
  }, [])

  const finishTwoStep = useCallback(async (challenge: string, code: string) => {
    const user = await api.twoStep(challenge, code)
    setMe(user)
    return user
  }, [])

  const refresh = useCallback(async () => {
    try {
      const user = await api.me()
      setMe(user)
    } catch {
      setMe(null)
    }
  }, [])

  const signOut = useCallback(async () => {
    try {
      await api.logout()
    } finally {
      setMe(null)
    }
  }, [])

  const completeSetup = useCallback(
    async (input: {
      org_name: string
      name: string
      email: string
      password: string
    }) => {
      const user = await api.setup(input)
      setMe(user)
      setSetup((current) => ({
        ...current,
        needs_setup: false,
        org_name: input.org_name.trim(),
      }))
    },
    [],
  )

  const acceptInvite = useCallback(
    async (token: string, name: string, password: string) => {
      const user = await api.acceptInvite({ token, name, password })
      setMe(user)
    },
    [],
  )

  const acceptMemberInvite = useCallback(
    async (token: string, name: string, password: string) => {
      await api.acceptMemberInvite({ token, name, password })
      // The accept route signs the member in; read the session back.
      await refresh()
    },
    [refresh],
  )

  const expire = useCallback(() => setMe(null), [])

  const value = useMemo(
    () => ({
      me,
      setup,
      ready,
      signIn,
      finishTwoStep,
      signOut,
      refresh,
      completeSetup,
      acceptInvite,
      acceptMemberInvite,
      expire,
    }),
    [
      me,
      setup,
      ready,
      signIn,
      finishTwoStep,
      signOut,
      refresh,
      completeSetup,
      acceptInvite,
      acceptMemberInvite,
      expire,
    ],
  )

  return <AuthContext.Provider value={value}>{children}</AuthContext.Provider>
}

export function useAuth(): AuthValue {
  const value = useContext(AuthContext)
  if (!value) throw new Error('useAuth outside AuthProvider')
  return value
}
