/* oxlint-disable react/only-export-components -- context module exports its hook */
import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
} from 'react'
import type { ReactNode } from 'react'
import { api, UnauthorizedError } from './api'
import { anyChatKey, forgetChatKeys } from './chatLock'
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
  /** The password a member just typed, kept in memory only until the chat
   * page has opened the lock on their chats. `null` when it is not known. */
  peekPassword: () => string | null
  forgetPassword: () => void
}

const AuthContext = createContext<AuthValue | null>(null)

export function AuthProvider({ children }: { children: ReactNode }) {
  const [me, setMe] = useState<Me | null | undefined>(undefined)
  const [setup, setSetup] = useState<SetupStatus | null>(null)
  const [ready, setReady] = useState(false)
  const passwordRef = useRef<string | null>(null)

  /** Someone is signed in. Another person's chat key must not stay here. */
  const enter = useCallback((user: Me, password: string | null = null) => {
    forgetChatKeys(user.id)
    // Only a member's sign-in opens a chat lock.
    passwordRef.current = user.role === 'member' ? password : null
    setMe(user)
  }, [])

  /** The session has ended: the chat key leaves this browser with it. */
  const leave = useCallback(() => {
    forgetChatKeys()
    passwordRef.current = null
    setMe(null)
  }, [])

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
          // A chat key is still here: delete it if its session has ended, for
          // example after a password reset.
          if (anyChatKey()) {
            await api.me().catch((cause: unknown) => {
              if (cause instanceof UnauthorizedError) forgetChatKeys()
            })
            if (!live) return
          }
          setMe(null)
          setReady(true)
          return
        }
        try {
          const user = await api.me()
          if (live) enter(user)
        } catch (cause) {
          // Only a real "signed out" answer deletes the chat key: a hub that
          // is restarting must not cost a guest their chats.
          if (live) {
            if (cause instanceof UnauthorizedError) leave()
            else setMe(null)
          }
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
  }, [enter, leave])

  const signIn = useCallback(async (email: string, password: string) => {
    const result = await api.login(email, password)
    if (!isTwoStepChallenge(result)) enter(result, password)
    return result
  }, [enter])

  const finishTwoStep = useCallback(async (challenge: string, code: string) => {
    const user = await api.twoStep(challenge, code)
    enter(user)
    return user
  }, [enter])

  const refresh = useCallback(async () => {
    try {
      const user = await api.me()
      // The password stays known: accepting the notice also comes here.
      enter(user, passwordRef.current)
    } catch (cause) {
      if (cause instanceof UnauthorizedError) leave()
      else setMe(null)
    }
  }, [enter, leave])

  const signOut = useCallback(async () => {
    try {
      await api.logout()
    } finally {
      leave()
    }
  }, [leave])

  const completeSetup = useCallback(
    async (input: {
      org_name: string
      name: string
      email: string
      password: string
    }) => {
      const user = await api.setup(input)
      enter(user)
      setSetup((current) => ({
        ...current,
        needs_setup: false,
        org_name: input.org_name.trim(),
      }))
    },
    [enter],
  )

  const acceptInvite = useCallback(
    async (token: string, name: string, password: string) => {
      const user = await api.acceptInvite({ token, name, password })
      enter(user)
    },
    [enter],
  )

  const acceptMemberInvite = useCallback(
    async (token: string, name: string, password: string) => {
      await api.acceptMemberInvite({ token, name, password })
      // The chat page makes the lock for this member's chats with it.
      passwordRef.current = password
      // The accept route signs the member in; read the session back.
      await refresh()
    },
    [refresh],
  )

  const expire = leave

  const peekPassword = useCallback(() => passwordRef.current, [])
  const forgetPassword = useCallback(() => {
    passwordRef.current = null
  }, [])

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
      peekPassword,
      forgetPassword,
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
      peekPassword,
      forgetPassword,
    ],
  )

  return <AuthContext.Provider value={value}>{children}</AuthContext.Provider>
}

export function useAuth(): AuthValue {
  const value = useContext(AuthContext)
  if (!value) throw new Error('useAuth outside AuthProvider')
  return value
}
