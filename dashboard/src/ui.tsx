/* oxlint-disable react/only-export-components -- shared UI helpers live here */
import { useEffect } from 'react'
import type { ReactNode } from 'react'

export type Tone = 'ready' | 'warn' | 'off' | 'danger'

export function Pill({ tone, children }: { tone: Tone; children: ReactNode }) {
  return <span className={`pill pill-${tone}`}>{children}</span>
}

export function PageHead({
  title,
  intro,
  actions,
}: {
  title: string
  intro: string
  actions?: ReactNode
}) {
  return (
    <div className="page-head">
      <div>
        <h1>{title}</h1>
        <p className="intro">{intro}</p>
      </div>
      {actions ? <div className="btn-row">{actions}</div> : null}
    </div>
  )
}

export function Empty({
  title,
  children,
}: {
  title: string
  children?: ReactNode
}) {
  return (
    <div className="empty">
      <strong>{title}</strong>
      {children ? <span>{children}</span> : null}
    </div>
  )
}

/** Right-side panel shared by every add/edit flow. */
export function Drawer({
  title,
  onClose,
  children,
  footer,
}: {
  title: string
  onClose: () => void
  children: ReactNode
  footer?: ReactNode
}) {
  useEscape(onClose)
  return (
    <div
      className="overlay"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) onClose()
      }}
    >
      <div className="drawer" role="dialog" aria-modal="true" aria-label={title}>
        <div className="drawer-head">
          <h2>{title}</h2>
          <button
            type="button"
            className="btn btn-secondary btn-sm"
            onClick={onClose}
          >
            Close
          </button>
        </div>
        <div className="drawer-body">{children}</div>
        {footer ? <div className="drawer-foot">{footer}</div> : null}
      </div>
    </div>
  )
}

/** Simple centred dialog for confirmations and one-time links. */
export function Modal({
  title,
  onClose,
  children,
  footer,
}: {
  title: string
  onClose: () => void
  children: ReactNode
  footer?: ReactNode
}) {
  useEscape(onClose)
  return (
    <div className="modal-overlay">
      <div
        className="modal"
        role="dialog"
        aria-modal="true"
        aria-label={title}
      >
        <h2>{title}</h2>
        {children}
        {footer ? <div className="btn-row">{footer}</div> : null}
      </div>
    </div>
  )
}

function useEscape(onClose: () => void) {
  useEffect(() => {
    function onKey(event: KeyboardEvent) {
      if (event.key === 'Escape') onClose()
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [onClose])
}

export interface Strength {
  score: 0 | 1 | 2 | 3 | 4
  label: string
  className: string
}

/** A rough, honest password strength estimate for the setup screen. */
export function passwordStrength(password: string): Strength {
  if (password.length === 0) {
    return { score: 0, label: '', className: '' }
  }
  let points = 0
  if (password.length >= 8) points += 1
  if (password.length >= 12) points += 1
  if (password.length >= 16) points += 1
  if (/[a-z]/.test(password) && /[A-Z]/.test(password)) points += 1
  if (/\d/.test(password) && /[^A-Za-z0-9]/.test(password)) points += 1
  const score = Math.min(4, points) as Strength['score']
  const labels = ['Very weak', 'Weak', 'Fair', 'Good', 'Strong']
  const classes = [
    'strength-weak',
    'strength-weak',
    'strength-fair',
    'strength-good',
    'strength-strong',
  ]
  return { score, label: labels[score], className: classes[score] }
}

export function PasswordStrength({ password }: { password: string }) {
  const strength = passwordStrength(password)
  if (password.length === 0) return null
  return (
    <div className="strength">
      <div className="strength-bar" aria-hidden="true">
        <span
          className={strength.className}
          style={{ width: `${(strength.score / 4) * 100}%` }}
        />
      </div>
      <span className="strength-label" data-testid="password-strength">
        Password strength: {strength.label}
      </span>
    </div>
  )
}
