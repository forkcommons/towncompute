/* oxlint-disable react/only-export-components -- hooks that come with their dialog */
import { useRef, useState } from 'react'
import { useNavigate } from 'react-router-dom'
import { useAuth } from './auth'
import { hasOnlyHereKey } from './chatLock'
import { useT } from './i18n'
import { Modal } from './ui'

/** A warning that does not depend on colour: a heavy border and the word. */
export function LockWarning({
  lines,
  alert = true,
}: {
  lines: string[]
  alert?: boolean
}) {
  const { t } = useT()
  return (
    <div
      className="lock-warning"
      role={alert ? 'alert' : undefined}
      data-testid="lock-warning"
    >
      <p className="lock-warning-word">{t('lock.warning')}</p>
      {lines.map((line) => (
        <p key={line}>{line}</p>
      ))}
    </div>
  )
}

/**
 * Sign out and go to the sign-in page. A guest whose only key is here is
 * warned first, and stays signed in when the hub did not end the session.
 */
export function useLeave(keyIsUseless = false) {
  const { me, signOut } = useAuth()
  const { t } = useT()
  const navigate = useNavigate()
  const [warning, setWarning] = useState(false)
  const [failed, setFailed] = useState(false)
  // Where to go after the warning.
  const forgot = useRef(false)

  async function go() {
    setWarning(false)
    setFailed(false)
    try {
      await signOut(forgot.current)
      navigate('/signin', { replace: true })
    } catch {
      setFailed(true)
    }
  }

  function leave(toForgot = false) {
    forgot.current = toForgot
    if (!keyIsUseless && me && hasOnlyHereKey(me.id)) setWarning(true)
    else void go()
  }

  const view = (
    <>
      {failed ? (
        <p className="form-error" role="alert">
          {t('lock.signOutFailed')}
        </p>
      ) : null}
      {warning ? (
        <GuestSignOutWarning
          onCancel={() => setWarning(false)}
          onSignOut={() => void go()}
        />
      ) : null}
    </>
  )
  return { leave, view }
}

/** A guest's only key is in this browser, so signing out ends their chats. */
function GuestSignOutWarning({
  onCancel,
  onSignOut,
}: {
  onCancel: () => void
  onSignOut: () => void
}) {
  const { t } = useT()
  const { me } = useAuth()
  // A guest who joined the staff can still save a backup code first.
  const staff = me?.role === 'staff'
  return (
    <Modal
      title={t('lock.guestSignOutTitle')}
      onClose={onCancel}
      footer={
        <>
          <button type="button" className="btn btn-secondary" onClick={onCancel}>
            {t('lock.staySignedIn')}
          </button>
          <button type="button" className="btn btn-danger" onClick={onSignOut}>
            {t('chat.signOut')}
          </button>
        </>
      }
    >
      <LockWarning
        lines={[
          staff ? t('lock.staffSignOut') : t('lock.guestSignOut'),
          t('lock.codeWarn3'),
        ]}
      />
      <p>{staff ? t('lock.staffSaveCode') : t('lock.guestReturn')}</p>
    </Modal>
  )
}

/**
 * Before another person signs in on this browser: warn when a guest is still
 * signed in here, because their only key goes away with the new sign-in.
 */
export function useGuestKeyWarning() {
  const { guestAtRisk, giveUpKey } = useAuth()
  const { t } = useT()
  const [asking, setAsking] = useState<{ name: string; go: () => void } | null>(
    null,
  )

  async function guard(email: string, go: () => Promise<void>) {
    const guest = await guestAtRisk(email)
    if (guest) {
      setAsking({
        name: guest.name,
        go: () => {
          giveUpKey(guest)
          void go()
        },
      })
    } else {
      await go()
    }
  }

  const dialog = asking ? (
    <Modal
      title={t('lock.otherTitle')}
      onClose={() => setAsking(null)}
      footer={
        <>
          <button
            type="button"
            className="btn btn-secondary"
            onClick={() => setAsking(null)}
          >
            {t('report.cancel')}
          </button>
          <button
            type="button"
            className="btn btn-danger"
            onClick={() => {
              setAsking(null)
              asking.go()
            }}
          >
            {t('lock.otherSignIn')}
          </button>
        </>
      }
    >
      <LockWarning
        lines={[
          t('lock.other', { name: asking.name || t('lock.aGuest') }),
          t('lock.codeWarn3'),
        ]}
      />
    </Modal>
  ) : null
  return { guard, dialog }
}
