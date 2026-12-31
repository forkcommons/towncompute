/** Pure validation and formatting helpers for Settings -> Agent access. */

import type { AgentTokenRecord } from './types'

export const AGENT_MIN_TTL_SECONDS = 60
export const AGENT_MAX_TTL_SECONDS = 315_360_000 // 10 years
export const AGENT_DEFAULT_TTL_SECONDS = 2_592_000 // 30 days
export const AGENT_MIN_RATE_LIMIT_RPM = 1
export const AGENT_MAX_RATE_LIMIT_RPM = 600
export const AGENT_DEFAULT_RATE_LIMIT_RPM = 60
export const AGENT_MAX_LABEL_LENGTH = 80

export const AGENT_SCOPE_OPTIONS: ReadonlyArray<{
  id: 'read:health' | 'read:models' | 'read:usage'
  label: string
  help: string
}> = [
  {
    id: 'read:health',
    label: 'Read health & hub info (read:health)',
    help: 'Allows checking service reachability, version, and public hub policy.',
  },
  {
    id: 'read:models',
    label: 'Read model summary (read:models)',
    help: 'Allows reading the default model name and boolean engine flags.',
  },
  {
    id: 'read:usage',
    label: 'Read aggregate usage (read:usage)',
    help: 'Allows reading total active account and 30-day request counts only (no emails, names, or chat text).',
  },
]

export function validateMintForm(input: {
  label: string
  scopes: string[]
  ttlSeconds: string
  rateLimitRpm: string
}): { error: string | null; ttl: number; rpm: number } {
  const trimmed = input.label.trim()
  if (!trimmed) {
    return { error: 'Enter a label for this token.', ttl: 0, rpm: 0 }
  }
  if ([...trimmed].length > AGENT_MAX_LABEL_LENGTH) {
    return {
      error: `Label must be ${AGENT_MAX_LABEL_LENGTH} characters or fewer.`,
      ttl: 0,
      rpm: 0,
    }
  }
  if (input.scopes.length === 0) {
    return { error: 'Select at least one permission scope.', ttl: 0, rpm: 0 }
  }
  const ttl = Number(input.ttlSeconds)
  if (
    !Number.isInteger(ttl) ||
    ttl < AGENT_MIN_TTL_SECONDS ||
    ttl > AGENT_MAX_TTL_SECONDS
  ) {
    return {
      error: `Lifetime must be a whole number between ${AGENT_MIN_TTL_SECONDS} and ${AGENT_MAX_TTL_SECONDS} seconds (10 years).`,
      ttl: 0,
      rpm: 0,
    }
  }
  const rpm = Number(input.rateLimitRpm)
  if (
    !Number.isInteger(rpm) ||
    rpm < AGENT_MIN_RATE_LIMIT_RPM ||
    rpm > AGENT_MAX_RATE_LIMIT_RPM
  ) {
    return {
      error: `Rate limit must be a whole number between ${AGENT_MIN_RATE_LIMIT_RPM} and ${AGENT_MAX_RATE_LIMIT_RPM} requests per minute.`,
      ttl: 0,
      rpm: 0,
    }
  }
  return { error: null, ttl, rpm }
}

export function tokenStatus(
  record: AgentTokenRecord,
  nowMs: number = Date.now(),
): { label: string; tone: 'ready' | 'warn' | 'off' | 'danger' } {
  if (record.revoked_at) {
    return { label: 'Revoked', tone: 'off' }
  }
  const expiresMs = Date.parse(record.expires_at)
  if (Number.isFinite(expiresMs) && expiresMs <= nowMs) {
    return { label: 'Expired', tone: 'warn' }
  }
  return { label: 'Active', tone: 'ready' }
}

export function totalRejectedCount(summary: {
  invalid_token: number
  revoked_token: number
  expired_token: number
  scope_denied: number
  delegated_disabled: number
  rate_limited: number
  human_only_gate: number
  bad_request: number
  audit_write_failures: number
}): number {
  return (
    summary.invalid_token +
    summary.revoked_token +
    summary.expired_token +
    summary.scope_denied +
    summary.delegated_disabled +
    summary.rate_limited +
    summary.human_only_gate +
    summary.bad_request +
    summary.audit_write_failures
  )
}
