/* oxlint-disable react/only-export-components -- shared UI helpers live here */
import { useEffect, useRef } from 'react'
import type { ReactNode } from 'react'
import { en, useT } from './i18n'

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

/** A load failure with a way to try again without reloading the page. */
export function LoadError({
  message,
  onRetry,
}: {
  message: string
  onRetry?: () => void
}) {
  return (
    <div className="error-row" role="alert">
      <span className="error-text">{message}</span>
      {onRetry ? (
        <button type="button" className="btn btn-secondary btn-sm" onClick={onRetry}>
          Try again
        </button>
      ) : null}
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
  const dialog = useFocusTrap()
  return (
    <div
      className="overlay"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) onClose()
      }}
    >
      <div
        ref={dialog}
        tabIndex={-1}
        className="drawer"
        role="dialog"
        aria-modal="true"
        aria-label={title}
      >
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
  const dialog = useFocusTrap()
  return (
    <div className="modal-overlay">
      <div
        ref={dialog}
        tabIndex={-1}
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

const FOCUSABLE =
  'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])'

/**
 * Move focus into a dialog when it opens, keep Tab inside it, and return focus
 * to whatever opened it when it closes. The dialog element is focused unless it
 * contains a text field, in which case the first field gets focus.
 */
function useFocusTrap() {
  const ref = useRef<HTMLDivElement>(null)
  useEffect(() => {
    const node = ref.current
    if (!node) return
    const previous = document.activeElement as HTMLElement | null
    const fields = node.querySelectorAll<HTMLElement>(
      'input:not([disabled]), select:not([disabled]), textarea:not([disabled])',
    )
    ;(fields[0] ?? node).focus()

    function onKeyDown(event: KeyboardEvent) {
      if (event.key !== 'Tab') return
      const items = Array.from(
        node!.querySelectorAll<HTMLElement>(FOCUSABLE),
      )
      if (items.length === 0) {
        event.preventDefault()
        node!.focus()
        return
      }
      const first = items[0]
      const last = items[items.length - 1]
      if (event.shiftKey && document.activeElement === first) {
        event.preventDefault()
        last.focus()
      } else if (!event.shiftKey && document.activeElement === last) {
        event.preventDefault()
        first.focus()
      }
    }

    node.addEventListener('keydown', onKeyDown)
    return () => {
      node.removeEventListener('keydown', onKeyDown)
      if (previous && previous.isConnected) previous.focus()
    }
  }, [])
  return ref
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

export function PasswordStrength({
  password,
  english = false,
}: {
  password: string
  /** First setup is an English page whatever the browser's language is. */
  english?: boolean
}) {
  const { t } = useT()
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
      <span
        id="password-strength"
        className="strength-label"
        role="status"
        aria-live="polite"
        data-testid="password-strength"
      >
        {english
          ? en['strength.label'].replace('{level}', en[`strength.${strength.score}`])
          : t('strength.label', { level: t(`strength.${strength.score}`) })}
      </span>
    </div>
  )
}
