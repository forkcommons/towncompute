import { describe, expect, it } from 'vitest'
import { overallHeadline, stateLabel, stateTone } from './health'

describe('system status wording', () => {
  it('gives one plain headline per overall state', () => {
    expect(overallHeadline('ok')).toBe('Everything is working')
    expect(overallHeadline('warning')).toBe('Something needs attention')
    expect(overallHeadline('problem')).toBe('There is a problem')
  })

  it('labels and colours each part', () => {
    expect(stateLabel('ok')).toBe('Working')
    expect(stateLabel('warning')).toBe('Needs attention')
    expect(stateLabel('problem')).toBe('Problem')
    expect(stateTone('ok')).toBe('ready')
    expect(stateTone('warning')).toBe('warn')
    expect(stateTone('problem')).toBe('danger')
  })
})
