import { describe, expect, it } from 'vitest'
import {
  canLeaveModelStep,
  cleanHost,
  defaultPort,
  hostError,
  quickStartUrl,
  WIZARD_STEPS,
  zoneFromDomain,
} from './setupSteps'

describe('setup wizard steps', () => {
  it('has seven named steps', () => {
    expect(WIZARD_STEPS).toHaveLength(7)
    expect(WIZARD_STEPS[0].title).toBe('Organization and admin')
    expect(WIZARD_STEPS[6].title).toBe('Done')
  })

  it('starts the port at 443 with HTTPS and 8090 without', () => {
    expect(defaultPort('cert')).toBe(443)
    expect(defaultPort('self_signed')).toBe(443)
    expect(defaultPort('none')).toBe(8090)
    expect(defaultPort(null)).toBe(8090)
  })

  it('suggests the DNS zone from the address', () => {
    expect(zoneFromDomain('hub.example.org')).toBe('example.org')
    expect(zoneFromDomain('a.b.example.org')).toBe('b.example.org')
    expect(zoneFromDomain('https://Example.org/')).toBe('example.org')
    expect(zoneFromDomain('')).toBe('')
  })

  it('counts automatic HTTPS as HTTPS on', () => {
    expect(defaultPort('acme')).toBe(443)
    expect(quickStartUrl('hub.example.org', 443, 'acme')).toBe('https://hub.example.org')
  })

  it('cleans a pasted address', () => {
    expect(cleanHost('  https://AI.Example.org/ ')).toBe('ai.example.org')
    expect(cleanHost('http://127.0.0.1')).toBe('127.0.0.1')
    expect(cleanHost('   ')).toBe('')
  })

  it('explains a bad address in plain words', () => {
    expect(hostError('')).toMatch(/Enter the address/)
    expect(hostError('ai.example.org:443')).toMatch(/without a port/)
    expect(hostError('https://ai.example.org')).toBeNull()
  })

  it('builds the quick-start address and hides a default port', () => {
    expect(quickStartUrl('ai.example.org', 443, 'cert')).toBe('https://ai.example.org')
    expect(quickStartUrl('ai.example.org', 8443, 'self_signed')).toBe(
      'https://ai.example.org:8443',
    )
    expect(quickStartUrl('127.0.0.1', 8090, 'none')).toBe('http://127.0.0.1:8090')
  })

  it('leaves the model step only when that model is downloaded', () => {
    expect(canLeaveModelStep(null, ['phi4-mini'])).toBe(false)
    expect(canLeaveModelStep('gemma4:12b', ['phi4-mini'])).toBe(false)
    expect(canLeaveModelStep('phi4-mini:latest', ['phi4-mini'])).toBe(true)
  })
})
