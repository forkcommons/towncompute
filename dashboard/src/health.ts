import type { HealthState } from './types'

/** The one big line at the top of the System status page. */
export function overallHeadline(state: HealthState): string {
  switch (state) {
    case 'ok':
      return 'Everything is working'
    case 'warning':
      return 'Something needs attention'
    case 'problem':
      return 'There is a problem'
  }
}

/** A short label for one part's dot. */
export function stateLabel(state: HealthState): string {
  switch (state) {
    case 'ok':
      return 'Working'
    case 'warning':
      return 'Needs attention'
    case 'problem':
      return 'Problem'
  }
}

/** The pill tone that matches a part's state. */
export function stateTone(state: HealthState): 'ready' | 'warn' | 'danger' {
  switch (state) {
    case 'ok':
      return 'ready'
    case 'warning':
      return 'warn'
    case 'problem':
      return 'danger'
  }
}
