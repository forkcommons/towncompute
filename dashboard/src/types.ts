export interface Me {
  id: string
  display_name: string
  email: string | null
  role: string
  staff_role?: 'admin' | 'staff' | null
  /** A member or guest who has not accepted the current notice yet. */
  notice_required?: boolean
  /** Two-step sign-in is turned on for this staff member. */
  two_step_enabled?: boolean
  /** An administrator requires two-step sign-in and it is not set up yet. */
  two_step_required_setup?: boolean
}

/** The password step is right, but the second step is still needed. */
export interface TwoStepChallenge {
  two_step_required: true
  challenge: string
}

export type LoginResult = Me | TwoStepChallenge

export function isTwoStepChallenge(
  result: LoginResult,
): result is TwoStepChallenge {
  return (result as TwoStepChallenge).two_step_required === true
}

/** `GET /me/two-step` */
export interface TwoStepStatus {
  enabled: boolean
  required: boolean
  setup_pending: boolean
  recovery_codes_left: number
}

/** `POST /me/two-step/start` */
export interface TwoStepStart {
  secret: string
  secret_groups: string
  otpauth_uri: string
  account: string
  issuer: string
  qr_available: boolean
}

/** Staff activity row. */
export interface AuditRow {
  id: number
  actor_id: string | null
  actor_name: string
  action: string
  target_id: string | null
  target_name: string | null
  detail: Record<string, unknown>
  created_at: string
}

export interface AuditPage {
  rows: AuditRow[]
  page: number
  pages: number
  total: number
}

/** `GET /me/notice` */
export interface NoticeView {
  version: number
  accepted_version: number | null
  en: string
  es: string
}

/** `GET /admin/notice` */
export interface AdminNotice {
  version: number
  en: string
  es: string
}

/** An invite that was sent but not accepted yet. */
export interface PendingInvite {
  id: string
  email: string
  display_name: string | null
  sent_at: string
  expires_at: string
  emailed: boolean
}

export interface ResentInvite {
  id: string
  token: string
  email: string
  expires_at: string
  email_sent: boolean
  email_error: string | null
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
  two_step_enabled: boolean
  /** The account is locked until this moment after wrong passwords. */
  locked_until: string | null
}

export interface StaffInvite {
  token: string
  email: string
  role: 'admin' | 'staff'
  expires_at: string
  email_sent: boolean
  email_error: string | null
}

export interface MemberInvite {
  id: string
  token: string
  email: string
  expires_at: string
  email_sent: boolean
  email_error: string | null
}

export interface Person {
  id: string
  display_name: string
  email: string | null
  role: string
  staff_role: 'admin' | 'staff' | null
  /** active | suspended | removed */
  status: 'active' | 'suspended' | 'removed'
  /** The address a removed person had, once it is free for a new account. */
  former_email?: string | null
  account_id: string | null
  has_active_key: boolean
  key_created_at: string | null
  has_tool_key: boolean
  last_used: string | null
}

export interface EmailSettings {
  configured: boolean
  server: string | null
  port: number
  security: 'starttls' | 'tls' | 'none'
  username: string | null
  password_set: boolean
  from_address: string | null
  from_name: string | null
}

export interface EmailTestResult {
  ok: boolean
  error?: string
}

export interface OrgSettings {
  monthly_allowance_cents: number
  mode: 'report_only' | 'enforce'
  reminder_at_pct: number
  grace_days: number
  local_only: boolean
  /** Every staff member must use two-step sign-in. */
  require_two_step: boolean
  /** Fixed on by the server (TOWNCOMPUTE_LOCAL_ONLY=1); the switch is read-only. */
  local_only_forced: boolean
}

export interface UsageRow {
  id: string
  account_id: string
  request_id: string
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
  model_name: string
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
  created_at: string
  expires_at: string
  redeemed_at: string | null
  expired_at: string | null
  guest_name: string | null
  guest_email: string | null
  spend_cents: number
  cap_cents: number
  status: 'waiting' | 'active' | 'expired'
}

export interface CreatedGuest {
  id: string
  code: string
  code_prefix: string
  invited_by: string
  expires_at: string
}

export interface DailyMetric {
  day: string
  requests: number
  tokens: number
  tokens_in: number
  tokens_out: number
  spend_cents: number
  peer_routed: number
  energy_wh_est: number
  /** Published factor behind the estimate, Wh per 1,000 output tokens. */
  energy_factor_wh_per_1k?: number | null
  /** Where that factor comes from. */
  energy_source_url?: string | null
  served_by: Record<string, number>
  /** Who answered. Missing from an older hub, and `null` for a day whose
   * receipts are not all there any more. */
  answered_by?: {
    this_computer: number
    other_computer: number
    backup: number
    /** Answered here, but not recorded by which computer. */
    unknown: number
  } | null
}

export interface ToolKey {
  id: string
  person_id: string
  key: string
  last4: string
}

export interface RedeemResult {
  ok: boolean
  message: string
  guest_person_id: string
}

/** `GET /me`: profile plus this period's balance. */
export interface MeSummary extends Me {
  account_id: string | null
  account_kind: string | null
  period_start: string
  allowance_cents: number
  topup_cents: number
  spend_cents: number
  balance_cents: number
  /** True when the organization cuts off at zero balance. */
  allowance_enforced: boolean
  /** True when a monthly allowance or top-up exists, so a balance means something. */
  allowance_set: boolean
  keep_chat_history: boolean
  /** True when a web search server is set up, so the chat page shows the toggle. */
  web_search_available: boolean
}

/** The private key locked with a key made from the password. Base64 fields. */
export interface PasswordLocked {
  alg: string
  ops: number
  mem: number
  salt: string
  nonce: string
  data: string
}

/** The private key locked with the backup code. */
export interface RecoveryLocked {
  alg: string
  nonce: string
  data: string
}

/** `GET /me/chat-key` */
export interface ChatKeyView {
  /** This person's chats are saved locked, so a key is needed. */
  needed: boolean
  /** False for a guest who never set a password: there is no backup code. */
  has_password: boolean
  public_key: string | null
  password_locked: PasswordLocked | null
  recovery_locked: RecoveryLocked | null
  /** Saved chats that only this person's key opens. */
  locked_chats: number
}

export interface ChatSummary {
  id: string
  /** A sealed box when `sealed` is true. */
  title: string
  sealed?: boolean
  /** From before the person joined the staff: private and read-only. */
  before_staff?: boolean
  /** Set by the page when the title does not open with this key. */
  unreadable?: boolean
  created_at: string
  updated_at: string
}

export interface StoredMessage {
  id: string
  role: 'user' | 'assistant'
  /** A sealed box when `sealed` is true. */
  content: string
  sealed?: boolean
  created_at: string
  usage_receipt_id: string | null
  served_by: string | null
  model: string | null
  routed_via: string | null
  receipt_verified: string | null
  phase_receipt: string | null
  request_id: string | null
  /** Web sources saved with this answer, when it used a search. One sealed
   * string when `sealed` is true. */
  sources?:
    | {
        n: number
        title: string
        url: string
        snippet?: string
      }[]
    | string
    | null
}

export interface ChatDetail extends ChatSummary {
  messages: StoredMessage[]
}

export interface ThisMachine {
  name: string
  os: string
  gpu_name: string | null
  gpu_backend: string | null
  memory_total_bytes: number | null
  memory_free_bytes: number | null
  disk_free_bytes: number | null
  disk_free_path?: string | null
  busy: boolean
  queued: number
  max_slots: number
  paused_reason: string | null
}

export interface MachinesResponse {
  reachable: boolean
  message?: string
  this_machine?: ThisMachine
  models_on_this_machine?: string[]
  peers?: { count: number; authorized_count: number }
}

export interface AiModel {
  id: string
  name: string
  size_bytes: number | null
  downloaded: boolean
  on_device: boolean
  fits_hardware: boolean
  in_use_for_members: boolean
  /** `strata` for a big model served by Strata, absent for LUCID models. */
  engine?: 'strata'
  /** The plain label shown in the chooser ("Big model (Strata)"). */
  label?: string
}

/** One starter model from the service's `models.lock`, shown even when LUCID
 * knows no models at all. */
export interface StarterModel {
  name: string
  label: string
  speed_quality: string
  size_bytes: number
  sha256: string
  url: string
  license: string
  recommended: boolean
  downloaded: boolean
}

export interface ModelsResponse {
  reachable: boolean
  message?: string
  member_model: string
  models: AiModel[]
  starter_models: StarterModel[]
}

/** Strata's live state, from `/health` and `/v1/models`. */
export interface StrataStatus {
  running: boolean
  model: string | null
  models: string[]
  error?: string
}

/** The Strata engine settings and live state. Never includes the key. */
export interface StrataSettings {
  enabled: boolean
  base_url: string
  key_set: boolean
  key_last4: string | null
  reasoning_budget_tokens: number
  stall_timeout_seconds: number
  queue_limit: number
  status: StrataStatus
}

export interface StrataSettingsInput {
  enabled: boolean
  base_url: string
  api_key?: string
  clear_key?: boolean
  reasoning_budget_tokens: number
  stall_timeout_seconds: number
  queue_limit: number
}

export interface DownloadProgress {
  state: 'idle' | 'downloading' | 'done' | 'failed'
  model?: string
  bytes_done?: number
  bytes_total?: number | null
  message?: string
}

/** One model on the "Your machines" page. */
export interface LucidModel extends AiModel {
  source: string | null
  /** The files are on this computer, even if LUCID has not imported them
   * yet (a model in an Ollama or LM Studio folder, or a folder you added). */
  on_this_computer: boolean
  provided: boolean
  local_path: string | null
  quantization: string | null
  cid: string | null
}

/** A computer LUCID found on the network. */
export interface LucidPeer {
  peer_id: string
  path: string | null
  authorized: boolean
  nickname: string | null
  /** Models this enrolled helper offers the group. */
  offers?: string[]
  /** Software version the helper last reported to the hub, if any. */
  version?: string | null
}

/** One enrolled computer, as "Your computers" lists it. */
export interface LucidHelper {
  peer_id: string
  name: string
  offers: string[]
  version?: string | null
}

export interface LucidSettings {
  manual_pause: boolean
  auto_pause_on_battery: boolean
  thermal_limit_c: number | null
  max_concurrent_remote_jobs: number | null
  serve_model_content: boolean
  providing_enabled: boolean
  paused_reason: string | null
  cluster_enabled: boolean
  cluster_rpc_peers: string[]
  cluster_tensor_split: string | null
  cluster_helper_budget_bytes: number | null
  cluster_auto_split: boolean
  cluster_slice_overrides: Record<string, number>
}

export interface LucidClusterHelper {
  label: string
  slices: number
  backend: string
  status: string
}

export interface LucidQuorum {
  model: string
  required_slices: number
  online_slices: number
  state: string
  reason: string | null
  local_slices: number | null
  helpers: LucidClusterHelper[]
}

export interface LucidCluster {
  cluster_enabled: boolean
  cluster_auto_split: boolean
  quorum: LucidQuorum[]
  local_node: {
    peer_id: string
    device_name: string
    available_memory_bytes: number
    backend: string
  } | null
  connected_peers: { peer_id: string; path: string; authorized: boolean }[]
}

export interface LucidRuntime {
  hardware?: {
    device_name?: string
    os?: string
    gpu_name?: string
    gpu_backend?: string
    total_memory_bytes?: number
    available_memory_bytes?: number
    free_disk_bytes?: number
    summary?: string
  }
  runtime?: {
    status?: string
    pinned_path?: string | null
    pinned_sha256?: string | null
    detected_path?: string | null
    downloadable_tag?: string | null
    downloadable_size_bytes?: number | null
  }
}

export interface LucidOverviewOk {
  reachable: true
  this_machine: ThisMachine
  settings: LucidSettings
  peers: LucidPeer[]
  helpers?: LucidHelper[]
  peer_count: number
  active_path: string | null
  models: LucidModel[]
  starter_models: StarterModel[]
  model_dirs: string[]
  member_model: string
  runtime: LucidRuntime
  cluster: LucidCluster | null
  probe: { discovered_models?: unknown[]; providing_enabled?: boolean } | null
}

export interface LucidOverviewDown {
  reachable: false
  message: string
  starter_models: StarterModel[]
}

export type LucidOverview = LucidOverviewOk | LucidOverviewDown

export interface LucidActionResult {
  restart_required?: boolean
  model_dirs?: string[]
  message?: string
  state?: string
  [key: string]: unknown
}

export interface LucidInvitation {
  invitation: string
  expires_at: string
  grant_expires_at: string
  /** One string to copy: the invitation, the hub's addresses and a back token. */
  join_code?: string
}

/** System status (R3b): one plain state per part of the service. */
export type HealthState = 'ok' | 'warning' | 'problem'

export interface ShareBase {
  base: string | null
  has_address: boolean
}

export interface HealthPart {
  key: string
  name: string
  state: HealthState
  message: string
  detail?: string
  link?: { label: string; href: string }
}

export interface HealthReport {
  overall: HealthState
  checked_at: string
  parts: HealthPart[]
}

export interface AlertEvent {
  id: string
  part: string
  state: HealthState
  message: string
  created_at: string
  emailed: boolean
}

export interface BackupSettings {
  folder: string | null
  keep_days: number
  daily_time: string
  enabled: boolean
}

export interface BackupRow {
  id: string
  file_name: string
  size_bytes: number
  started_at: string
  finished_at: string | null
  ok: boolean
  message: string | null
}

export interface BackupCheckResult {
  ok: boolean
  message: string
  people: number
  chats: number
  usage: number
  check_database?: string
}

/** One "Report a problem" message from a member, guest or staff member. */
export interface ProblemReport {
  id: string
  person_id: string | null
  display_name: string | null
  role: string
  page: string
  message: string
  contact_ok: boolean
  app_version: string | null
  user_agent: string | null
  created_at: string
  status: 'open' | 'done'
  done_at: string | null
  done_by: string | null
}

export interface ProblemReports {
  open: number
  reports: ProblemReport[]
}

/** `GET /admin/setup`: saved wizard progress and this computer's suggestions. */
export interface SetupWizardState {
  setup_step: number
  setup_completed_at: string | null
  org_name: string
  public_host: string | null
  public_port: number | null
  tls_mode: 'cert' | 'self_signed' | 'none' | 'acme' | null
  tls_cert_path: string | null
  tls_key_path: string | null
  support_contact: string | null
  member_model: string | null
  step: number
  completed: boolean
  default_model: string
  data_dir: string
  suggestions: { hostnames: string[]; addresses: string[] }
}

export interface CertificateInfo {
  subject: string
  issuer: string
  expires_at: string
  covers_host: boolean
  host: string
  cert_path: string
  key_path: string
}

export interface TlsSaved {
  tls_mode: 'cert' | 'self_signed' | 'none' | 'acme'
  tls_cert_path: string | null
  tls_key_path: string | null
  restart_required: boolean
  message: string
  certificate?: CertificateInfo
}

/** `GET/PUT /admin/https/acme/settings`: the saved Automatic certificate
 * settings. The Hostinger token is never returned, only `dns_token_set`. */
export interface AcmeSettings {
  domain: string | null
  email: string | null
  challenge: 'http-01' | 'dns-01'
  staging: boolean
  dns_provider: 'hostinger' | null
  dns_zone: string | null
  dns_token_set: boolean
  restart_required: boolean
}

/** `GET /admin/https/acme`: the last try and the saved certificate. */
export interface AcmeStatus {
  enabled: boolean
  message?: string
  domain?: string
  staging?: boolean
  challenge?: string
  directory?: string
  email_set?: boolean
  cert_present?: boolean
  cert_expires_at?: string | null
  last_attempt_at?: string | null
  last_error?: string | null
  dns_provider?: string | null
  dns_zone?: string | null
  dns_token_set?: boolean
}

/** `GET /admin/records/settings` */
export interface RecordsSettings {
  keep_chat_history: boolean
  /** Empty means chats are kept until someone deletes them. */
  retention_days: number | null
  /** People whose saved chats are locked the next time they sign in. */
  people_not_locked?: number
  /** People with unlocked chats who can no longer sign in, and their chats. */
  people_gone_not_locked?: number
  chats_gone_not_locked?: number
}

/** `GET /admin/records/preview` */
export interface RecordsPreview {
  chats: number
  messages: number
}

export type RecordsAction =
  | 'retention_delete'
  | 'export'
  | 'delete_on_request'
  | 'invite_reset'
  | 'start_over'
  | 'delete_unlocked'
  | 'staff_removed'
  | 'member_removed'

/** One line in the read-only records log. */
export interface RecordsLogRow {
  id: string
  action: RecordsAction
  person_id: string | null
  person_name: string | null
  staff_id: string | null
  staff_name: string | null
  reason: string | null
  chat_count: number
  created_at: string
}

export interface TestChatResult {
  answer: string
  model: string
  served_by: string
  provider_kind: string
  routed_via: string | null
  trust_label: string | null
  receipt_verified: string | null
  phase_receipt: string | null
}

export interface UpdateStatus {
  check_enabled: boolean
  current_version: string
  source_url: string
  last_checked_at: string | null
  state: 'never' | 'up_to_date' | 'available' | 'no_releases' | 'error'
  latest_version: string | null
  notes_url: string | null
  message: string | null
  /** The version kept for "Go back", when one was recorded. */
  previous_version: string | null
  /** True with a verified previous installer and a pre-update backup on disk. */
  can_go_back: boolean
  /** Windows only; other systems say going back is not available yet. */
  rollback_supported: boolean
  /** Linux and macOS: how an install started from the dashboard is going. */
  install_progress?: InstallProgress | null
}

export interface InstallProgress {
  /** waiting, running, done or failed. */
  state: 'waiting' | 'running' | 'done' | 'failed'
  message: string
  version: string
}

export interface UpdateCheck {
  state: string
  current: string
  latest: string | null
  notes_url: string | null
  message: string | null
}

export interface UpdateDownload {
  state: string
  file: string
  bytes: number
  sha256: string
  message: string
}

export interface UpdateInstall {
  state: string
  message: string
  command: string | null
}

export interface HardwareCheckFacts {
  generated_at?: string
  os?: string
  data_dir?: string
  total_memory_bytes?: number
  free_disk_bytes?: number
  graphics_devices?: string[]
  graphics_text?: string
  advice?: string[]
  role?: string
  fits_models?: { name: string; label: string; size_bytes: number }[]
  models?: { name: string; label: string; size_bytes: number }[]
}

export interface HardwareCheck {
  present: boolean
  message?: string
  check?: HardwareCheckFacts
}

export type AgentScope = 'read:health' | 'read:models' | 'read:usage'

export interface AgentPolicy {
  public_agents: boolean
  ai_training: boolean
  delegated_agents: boolean
}

export interface AgentTokenRecord {
  id: string
  label: string
  prefix: string
  scopes: string[]
  rate_limit_rpm: number
  created_at: string
  expires_at: string
  revoked_at: string | null
  created_by: string
}

export interface AgentTokenMintResponse {
  token: string
  record: AgentTokenRecord
}

export interface AgentAuditEntry {
  id: string
  timestamp: string
  token_id: string
  token_name: string
  method: string
  path_or_tool: string
  outcome: string
  status_code: number
}

export interface AgentRejectedSummary {
  invalid_token: number
  revoked_token: number
  expired_token: number
  scope_denied: number
  delegated_disabled: number
  rate_limited: number
  human_only_gate: number
  bad_request: number
  audit_write_failures: number
}

export interface AgentAccessSnapshot {
  policy: AgentPolicy
  corrupt_state: boolean
  tokens: AgentTokenRecord[]
  audit: AgentAuditEntry[]
  rejected_summary: AgentRejectedSummary
  ping_count: number
  scopes: string[]
}
