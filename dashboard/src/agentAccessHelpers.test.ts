import { describe, expect, it } from 'vitest'
import {
  AGENT_DEFAULT_RATE_LIMIT_RPM,
  AGENT_DEFAULT_TTL_SECONDS,
  AGENT_MAX_TTL_SECONDS,
  tokenStatus,
  totalRejectedCount,
  validateMintForm,
} from './agentAccessHelpers'

describe('agentAccess helpers', () => {
  it('accepts valid mint inputs', () => {
    const result = validateMintForm({
      label: 'Monitoring agent',
      scopes: ['read:health', 'read:usage'],
      ttlSeconds: String(AGENT_DEFAULT_TTL_SECONDS),
      rateLimitRpm: String(AGENT_DEFAULT_RATE_LIMIT_RPM),
    })
    expect(result.error).toBeNull()
    expect(result.ttl).toBe(AGENT_DEFAULT_TTL_SECONDS)
    expect(result.rpm).toBe(AGENT_DEFAULT_RATE_LIMIT_RPM)
  })

  it('rejects empty labels, missing scopes, and out-of-range TTL or RPM', () => {
    expect(
      validateMintForm({
        label: '   ',
        scopes: ['read:health'],
        ttlSeconds: '3600',
        rateLimitRpm: '60',
      }).error,
    ).toMatch(/label/i)
    expect(
      validateMintForm({
        label: 'A',
        scopes: [],
        ttlSeconds: '3600',
        rateLimitRpm: '60',
      }).error,
    ).toMatch(/scope/i)
    expect(
      validateMintForm({
        label: 'A',
        scopes: ['read:health'],
        ttlSeconds: String(AGENT_MAX_TTL_SECONDS + 1),
        rateLimitRpm: '60',
      }).error,
    ).toMatch(/10 years/i)
    expect(
      validateMintForm({
        label: 'A',
        scopes: ['read:health'],
        ttlSeconds: '3600',
        rateLimitRpm: '601',
      }).error,
    ).toMatch(/rate limit/i)
  })

  it('classifies token status accurately', () => {
    const base = {
      id: '1',
      label: 't',
      prefix: 'tc_agent_123456...',
      scopes: ['read:health'],
      rate_limit_rpm: 60,
      created_at: '2026-01-01T00:00:00Z',
      expires_at: '2027-01-01T00:00:00Z',
      revoked_at: null,
      created_by: 'Admin',
    }
    const now = Date.parse('2026-12-30T00:00:00Z')
    expect(tokenStatus(base, now).label).toBe('Active')
    expect(
      tokenStatus({ ...base, expires_at: '2026-12-01T00:00:00Z' }, now).label,
    ).toBe('Expired')
    expect(
      tokenStatus({ ...base, revoked_at: '2026-12-10T00:00:00Z' }, now).label,
    ).toBe('Revoked')
  })

  it('sums all rejected summary counters', () => {
    expect(
      totalRejectedCount({
        invalid_token: 1,
        revoked_token: 2,
        expired_token: 3,
        scope_denied: 4,
        delegated_disabled: 5,
        rate_limited: 6,
        human_only_gate: 7,
        bad_request: 8,
        audit_write_failures: 9,
      }),
    ).toBe(45)
  })
})
