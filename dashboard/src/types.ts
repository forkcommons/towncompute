export interface Me {
  id: string
  display_name: string
  email: string | null
  role: string
  staff_role?: 'admin' | 'staff' | null
}

export interface SetupStatus {
  needs_setup: boolean
  org_name: string
}

export interface StaffMember {
  id: string
  display_name: string
  email: string | null
  staff_role: 'admin' | 'staff' | null
  last_sign_in: string | null
}

export interface StaffInvite {
  token: string
  email: string
  role: 'admin' | 'staff'
  expires_at: string
}

export interface Person {
  id: string
  display_name: string
  email: string | null
  role: string
  staff_role: 'admin' | 'staff' | null
  account_id: string | null
  has_active_key: boolean
  key_created_at: string | null
}

export interface OrgSettings {
  monthly_allowance_cents: number
  mode: 'report_only' | 'enforce'
  reminder_at_pct: number
  grace_days: number
}

export interface UsageRow {
  id: string
  account_id: string
  litellm_request_id: string
  model: string
  tokens_in: number
  tokens_out: number
  spend_cents: number
  x_lucid_routed_via: string | null
  x_lucid_trust_label: string | null
  x_lucid_receipt_verified: string | null
  x_phase_receipt: string | null
  served_by: string | null
  created_at: string
}

export type OverflowKind =
  | 'coop'
  | 'ollama'
  | 'openai_compatible'
  | 'azure_openai'

export interface OverflowProvider {
  id: string
  kind: OverflowKind
  label: string
  base_url: string
  model: string
  api_version: string | null
  enabled: boolean
  priority: number
  key_set: boolean
  key_last4: string | null
  litellm_model_name: string
  updated_at: string | null
}

export interface OverflowInput {
  kind: OverflowKind
  label: string
  base_url: string
  model: string
  api_version?: string
  enabled: boolean
  api_key?: string
}

export interface OverflowTestResult {
  ok: boolean
  status?: number
  model_count?: number
  models?: string[]
  error?: string
}

export interface AllowanceRow {
  account_id: string
  person_id: string
  display_name: string
  email: string | null
  period_start: string
  period_end: string
  allowance_cents: number
  topup_cents: number
  spend_cents: number
  balance_cents: number
  state: 'ok' | 'reminded' | 'grace' | 'cutoff'
  mode: 'report_only' | 'enforce'
}

export interface GuestRow {
  id: string
  code_prefix: string
  invited_by: string
  invited_by_name: string
  expires_at: string
  redeemed_at: string | null
}

export interface CreatedGuest {
  id: string
  code: string
  code_prefix: string
  invited_by: string
  expires_at: string
}
