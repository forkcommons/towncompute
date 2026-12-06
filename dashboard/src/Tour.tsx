/* oxlint-disable react/only-export-components -- steps and helpers live with the tour */
import { useCallback, useEffect, useRef, useState } from 'react'
import { useT, type MessageKey } from './i18n'

/** One stop on the staff tour: a real page and two short sentences about it. */
interface TourStep {
  to: string
  title: MessageKey
  body: MessageKey
}

export const TOUR_STEPS: TourStep[] = [
  {
    to: '/activity',
    title: 'tour.activity.title',
    body: 'tour.activity.body',
  },
  { to: '/people', title: 'tour.people.title', body: 'tour.people.body' },
  {
    to: '/allowance',
    title: 'tour.allowance.title',
    body: 'tour.allowance.body',
  },
  {
    to: '/machines',
    title: 'tour.machines.title',
    body: 'tour.machines.body',
  },
  {
    to: '/providers',
    title: 'tour.providers.title',
    body: 'tour.providers.body',
  },
  { to: '/status', title: 'tour.status.title', body: 'tour.status.body' },
]

const FOCUSABLE =
  'a[href], button:not([disabled]), [tabindex]:not([tabindex="-1"])'

function storageKey(userId: string): string {
  return `tc_tour_seen:${userId}`
}

/** True when this staff member has already been shown the tour. */
export function tourSeen(userId: string): boolean {
  try {
    return window.localStorage.getItem(storageKey(userId)) === '1'
  } catch {
    return false
  }
}

function markTourSeen(userId: string): void {
  try {
    window.localStorage.setItem(storageKey(userId), '1')
  } catch {
    // Storage can be refused; the tour just shows again next time.
  }
}

/**
 * The short staff tour. It opens by itself the first time a staff member lands
 * on a staff page, and the "Take the tour" link opens it again on demand.
 *
 * The overlay lets clicks through, so the tour never traps someone who wants
 * to get on with their work. Focus still moves to the dialog and Tab stays
 * inside it while it is open.
 */
export function Tour({
  userId,
  startSignal,
}: {
  userId: string
  startSignal: number
}) {
  const { t } = useT()
  // First visit for this user, or the "Take the tour" link: open at once.
  // The link remounts the tour (see the key in App), so this runs again.
  const [open, setOpen] = useState(
    () => startSignal > 0 || !tourSeen(userId),
  )
  const [step, setStep] = useState(0)
  const dialog = useRef<HTMLDivElement>(null)

  const close = useCallback(() => {
    markTourSeen(userId)
    setOpen(false)
  }, [userId])

  // Once it has been shown, this user will not see it by itself again.
  useEffect(() => {
    if (open) markTourSeen(userId)
  }, [open, userId])

  // Focus the dialog, keep Tab inside it, and let Esc close it.
  useEffect(() => {
    if (!open) return
    const node = dialog.current
    if (!node) return
    const previous = document.activeElement as HTMLElement | null
    node.focus()

    function onKeyDown(event: KeyboardEvent) {
      if (event.key === 'Escape') {
        event.preventDefault()
        close()
        return
      }
      if (event.key !== 'Tab' || !node) return
      const items = Array.from(node.querySelectorAll<HTMLElement>(FOCUSABLE))
      if (items.length === 0) {
        event.preventDefault()
        node.focus()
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

    document.addEventListener('keydown', onKeyDown)
    return () => {
      document.removeEventListener('keydown', onKeyDown)
      if (previous && previous.isConnected) previous.focus()
    }
  }, [open, close])

  // Lift the sidebar link for this step above the dimmed page.
  useEffect(() => {
    if (!open) return
    document.body.classList.add('tour-open')
    const link = document.querySelector<HTMLElement>(
      `.sidebar nav a[href="${TOUR_STEPS[step].to}"]`,
    )
    link?.classList.add('tour-highlight')
    return () => {
      document.body.classList.remove('tour-open')
      link?.classList.remove('tour-highlight')
    }
  }, [open, step])

  if (!open) return null

  const current = TOUR_STEPS[step]
  const last = step === TOUR_STEPS.length - 1

  return (
    <div className="tour-overlay">
      <div
        ref={dialog}
        tabIndex={-1}
        className="tour-card"
        role="dialog"
        aria-labelledby="tour-title"
        aria-describedby="tour-body"
      >
        <p className="tour-count">
          {t('tour.step', { current: step + 1, total: TOUR_STEPS.length })}
        </p>
        <p id="tour-title" className="tour-title">
          {t(current.title)}
        </p>
        <p id="tour-body" className="tour-body">
          {t(current.body)}
        </p>
        <div className="tour-actions">
          <button
            type="button"
            className="btn btn-secondary btn-sm"
            onClick={close}
          >
            {t('tour.skip')}
          </button>
          <span className="tour-spacer" />
          <button
            type="button"
            className="btn btn-secondary btn-sm"
            disabled={step === 0}
            onClick={() => setStep((value) => Math.max(0, value - 1))}
          >
            {t('tour.back')}
          </button>
          {last ? (
            <button
              type="button"
              className="btn btn-primary btn-sm"
              onClick={close}
            >
              {t('tour.done')}
            </button>
          ) : (
            <button
              type="button"
              className="btn btn-primary btn-sm"
              onClick={() =>
                setStep((value) => Math.min(TOUR_STEPS.length - 1, value + 1))
              }
            >
              {t('tour.next')}
            </button>
          )}
        </div>
      </div>
    </div>
  )
}
