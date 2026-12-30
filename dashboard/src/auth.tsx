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
import { api, MUST_ENROL_EVENT, UnauthorizedError } from './api'
import {
  anyChatKey,
  anyOnlyHereKey,
  forgetChatKey,
  forgetCopiedChatKeys,
  hasOnlyHereKey,
} from './chatLock'
import { isTwoStepChallenge } from './types'
import type { LoginResult, Me, SetupStatus } from './types'

interface AuthValue {
  /** The hub did not answer when this page opened. */
  unreachable: boolean
  /** `undefined` while the session is being checked, `null` when signed out. */
  me: Me | null | undefined
  setup: SetupStatus | null
  ready: boolean
  /** Password step. A staff member with two-step sign-in gets a challenge
   * back instead of a session. */
  signIn: (email: string, password: string) => Promise<LoginResult>
  /** Second step: the six-digit code or a recovery code. */
  finishTwoStep: (challenge: string, code: string) => Promise<Me>
  /** Rejects, and stays signed in, when the hub did not end the session and
   * leaving would delete a guest's only key. With `forgot`, the sign-in page
   * opens at "Forgot your password?". */
  signOut: (forgot?: boolean) => Promise<void>
  forgotPassword: boolean
  /** Someone else is signed in here as a guest and this browser holds the only
   * key to their chats. `email` is who wants to sign in now. */
  guestAtRisk: (email: string) => Promise<GuestAtRisk | null>
  /** The warning was confirmed: that guest's key goes at the next sign-in. */
  giveUpKey: (guest: GuestAtRisk) => void
  /** Another person signed in on this browser while this page was open. */
  personChanged: boolean
  /** Re-read the session after a sign-in performed outside this context. */
  refresh: () => Promise<void>
  completeSetup: (input: {
    org_name: string
    name: string
    email: string
    password: string
  }) => Promise<void>
  /** A person who already has two-step sign-in gets a challenge back. */
  acceptInvite: (token: string, name: string, password: string) => Promise<LoginResult>
  acceptMemberInvite: (token: string, name: string, password: string) => Promise<void>
  /** Drop the local session after a 401 from any screen. */
  expire: () => void
  /** The password this person just typed, kept in memory only until the chat
   * page has opened the lock on their chats. `null` when it is not known. */
  peekPassword: (personId: string) => string | null
  forgetPassword: () => void
}

interface GuestAtRisk {
  name: string
  /** `null` when the hub did not say who is signed in. */
  id: string | null
}

const AuthContext = createContext<AuthValue | null>(null)

export function AuthProvider({ children }: { children: ReactNode }) {
  const [me, setMe] = useState<Me | null | undefined>(undefined)
  const [setup, setSetup] = useState<SetupStatus | null>(null)
  const [ready, setReady] = useState(false)
  const [unreachable, setUnreachable] = useState(false)
  const [attempt, setAttempt] = useState(0)
  const [personChanged, setPersonChanged] = useState(false)
  const [forgotPassword, setForgotPassword] = useState(false)
  const passwordRef = useRef<{ personId: string; password: string } | null>(null)

  const givenUpRef = useRef<string | null>(null)

  /** Someone is signed in. Another person's key goes when the hub has a copy of
   * it, or when its loss was confirmed. Another person's password must not be
   * tried on this person's lock. */
  const enter = useCallback((user: Me, password: string | null = null) => {
    forgetCopiedChatKeys(user.id)
    const givenUp = givenUpRef.current
    givenUpRef.current = null
    if (givenUp && givenUp !== user.id) forgetChatKey(givenUp)
    if (password !== null && user.role !== 'staff') {
      passwordRef.current = { personId: user.id, password }
    } else if (passwordRef.current?.personId !== user.id) {
      passwordRef.current = null
    }
    setPersonChanged(false)
    setForgotPassword(false)
    setMe(user)
  }, [])

  /** The session has ended. Keys with a copy on the hub leave this browser; a
   * guest's only key stays until the guest signs out. */
  const leave = useCallback(() => {
    forgetCopiedChatKeys()
    passwordRef.current = null
    setPersonChanged(false)
    setMe(null)
  }, [])

  const meRef = useRef(me)
  useEffect(() => {
    meRef.current = me
  }, [me])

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
        setUnreachable(false)
        setSetup(status)
        if (status.needs_setup || isAuthScreen) {
          // A chat key is still here: delete it if its session has ended, for
          // example after a password reset.
          if (anyChatKey()) {
            await api.me().catch((cause: unknown) => {
              if (cause instanceof UnauthorizedError) forgetCopiedChatKeys()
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
        setUnreachable(true)
        setMe(null)
        setReady(true)
      })

    return () => {
      live = false
    }
  }, [enter, leave, attempt])

  // A hub that did not answer is asked again: every few seconds, and when the
  // person comes back to the page.
  useEffect(() => {
    if (!unreachable) return
    const again = () => setAttempt((n) => n + 1)
    const timer = window.setInterval(again, 5000)
    window.addEventListener('focus', again)
    return () => {
      window.clearInterval(timer)
      window.removeEventListener('focus', again)
    }
  }, [unreachable])

  useEffect(() => {
    const mustEnrol = () =>
      setMe((current) =>
        current && !current.two_step_required_setup
          ? { ...current, two_step_required_setup: true }
          : current,
      )
    window.addEventListener(MUST_ENROL_EVENT, mustEnrol)
    return () => window.removeEventListener(MUST_ENROL_EVENT, mustEnrol)
  }, [])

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
      enter(user)
      setPersonChanged(meRef.current != null && meRef.current.id !== user.id)
    } catch (cause) {
      // Anything else (a busy or restarting hub) does not sign anyone out.
      if (cause instanceof UnauthorizedError) leave()
    }
  }, [enter, leave])

  const signOut = useCallback(async (forgot = false) => {
    const id = meRef.current?.id
    try {
      await api.logout()
    } catch (cause) {
      const ended = cause instanceof UnauthorizedError
      if (!ended && id && hasOnlyHereKey(id)) throw cause
    }
    if (id) forgetChatKey(id)
    setForgotPassword(forgot)
    leave()
  }, [leave])

  const guestAtRisk = useCallback(async (email: string) => {
    givenUpRef.current = null
    if (!anyOnlyHereKey()) return null
    try {
      const user = await api.me()
      const same = user.email?.toLowerCase() === email.trim().toLowerCase()
      return !hasOnlyHereKey(user.id) || same
        ? null
        : { name: user.display_name, id: user.id }
    } catch (cause) {
      // Nobody is signed in here, so a new sign-in ends nothing. A guest's key
      // stays for the case that the guest has a password by now.
      return cause instanceof UnauthorizedError ? null : { name: '', id: null }
    }
  }, [])

  const giveUpKey = useCallback((guest: GuestAtRisk) => {
    givenUpRef.current = guest.id
  }, [])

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
      const result = await api.acceptInvite({ token, name, password })
      if (!isTwoStepChallenge(result)) enter(result)
      return result
    },
    [enter],
  )

  const acceptMemberInvite = useCallback(
    async (token: string, name: string, password: string) => {
      const { id } = await api.acceptMemberInvite({ token, name, password })
      // The chat page makes the lock for this member's chats with it.
      passwordRef.current = { personId: id, password }
      // The accept route signs the member in; read the session back.
      await refresh()
    },
    [refresh],
  )

  const expire = leave

  const peekPassword = useCallback(
    (personId: string) =>
      passwordRef.current?.personId === personId
        ? passwordRef.current.password
        : null,
    [],
  )
  const forgetPassword = useCallback(() => {
    passwordRef.current = null
  }, [])

  const value = useMemo(
    () => ({
      me,
      setup,
      ready,
      unreachable,
      signIn,
      finishTwoStep,
      signOut,
      guestAtRisk,
      giveUpKey,
      personChanged,
      forgotPassword,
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
      unreachable,
      signIn,
      finishTwoStep,
      signOut,
      guestAtRisk,
      giveUpKey,
      personChanged,
      forgotPassword,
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
