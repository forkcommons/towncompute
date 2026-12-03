# TownCompute architecture

This document describes how the parts fit together, how a request moves through
them, what data is stored, and what is not built yet. It matches the code in this
repository on Dec 3 2026.

## 1. Context

TownCompute is the organization-owned layer between members and AI models. It
adds identity, keys, allowances, records and backup routing on top of a local
inference network and an off-the-shelf gateway.

```mermaid
flowchart TB
    Member["Member"]
    Staff["Staff or admin"]
    Org["Organization<br/>town, library, co-op, nonprofit"]
    TownCompute["TownCompute<br/>community AI hub"]
    Local["Local machines<br/>LUCID network"]
    Backup["Backup providers<br/>Inference Co-op, Ollama,<br/>OpenAI-compatible, Azure"]

    Member -->|"chats"| TownCompute
    Staff -->|"runs and configures"| TownCompute
    Org -->|"owns and governs"| TownCompute
    TownCompute -->|"local inference first"| Local
    TownCompute -.->|"fallback"| Backup
```

The organization owns the hub. Members are not customers of a remote AI company;
they are people the organization serves.

## 2. Containers and components

```mermaid
flowchart LR
    subgraph Browser
        Chat["LibreChat<br/>members' chat page"]
        Dash["Staff dashboard<br/>React + Vite"]
    end

    subgraph Server["Organization server"]
        Service["TownCompute service<br/>Rust, axum"]
        Gateway["LiteLLM 1.112.1<br/>gateway"]
        DB[("Postgres<br/>service data")]
        GWDB[("Postgres<br/>LiteLLM data")]
        Lucid["LUCID<br/>local inference"]
    end

    Peers["Trusted peer machines<br/>LUCID circle"]
    Providers["Backup providers"]

    Chat -->|"POST /v1/chat/completions<br/>Bearer app token<br/>X-TownCompute-User"| Service
    Dash -->|"/auth, /admin, /setup"| Service
    Service -->|"admin API<br/>master key"| Gateway
    Service -->|"forward with person's key"| Gateway
    Service --> DB
    Gateway --> GWDB
    Gateway -->|"OpenAI-compatible /v1"| Lucid
    Gateway -.->|"fallback"| Providers
    Lucid <-->|"peer routing"| Peers
```

### Components

| Component | Language / stack | Responsibility |
| --- | --- | --- |
| TownCompute service | Rust, axum, sqlx, Postgres | Staff auth, first-run setup, people and accounts, encrypted keys, allowance engine, key injector, receipts, provider sync |
| Staff dashboard | React 19, TypeScript, Vite, react-router | Screens for Activity, People & keys, Guest invites, Monthly allowance, Backup AI providers, Staff |
| LiteLLM | Python, Postgres-backed | Keys, budgets, spend, provider routing and fallbacks |
| LUCID | Rust (separate project, AGPL) | Local and peer inference, signed receipts |
| LibreChat | Node.js (separate project) | Members' chat UI |
| Postgres | Database | Service data and LiteLLM data, in separate databases |

The service talks to the dashboard and to LiteLLM over HTTP. The dashboard never
talks to Postgres directly.

## 3. Request flows

### 3.1 A member chats, answered locally

```mermaid
sequenceDiagram
    autonumber
    participant M as Member
    participant L as LibreChat
    participant S as TownCompute service
    participant G as LiteLLM
    participant D as LUCID local
    participant P as Postgres

    M->>L: Type a question
    L->>S: POST /v1/chat/completions with app token and member email
    S->>S: Check app token and X-TownCompute-User
    S->>P: Load the member's active key
    S->>G: GET /key/info for spend
    S->>S: Evaluate allowance
    S->>G: POST /v1/chat/completions with the member's key
    S->>G: Add fallback list when providers are enabled
    G->>D: OpenAI-compatible request
    D-->>G: Answer and LUCID headers
    G-->>S: Streamed answer, cost and headers
    S->>P: Insert one usage_receipts row
    S-->>L: Stream the answer
    L-->>M: Show the answer
```

### 3.2 A member chats, LUCID cannot answer

```mermaid
sequenceDiagram
    autonumber
    participant S as TownCompute service
    participant G as LiteLLM
    participant D as LUCID
    participant B as Backup provider

    S->>G: Forward request with member key and fallbacks
    G->>D: Try the local model
    D--xG: Error, timeout or model unavailable
    G->>B: Try the first enabled fallback
    B-->>G: Answer
    G-->>S: Answer, cost and provider headers
    S->>S: served_by records the provider label
    S-->>S: Save receipt and return the answer
```

The service writes the fallback list into the request body as
`fallbacks: [{"*": [names...]}]`, in provider priority order. LiteLLM performs
the failover; the service does not retry itself.

### 3.3 Staff sign-in

```mermaid
sequenceDiagram
    autonumber
    participant A as Staff browser
    participant D as Dashboard
    participant S as TownCompute service
    participant P as Postgres

    A->>D: Enter email and password
    D->>S: POST /auth/login
    S->>P: Find person and staff credential
    S->>S: Verify Argon2id hash and role = staff
    alt Valid staff
        S->>P: Insert session with SHA-256 token hash
        S-->>D: 200 with Set-Cookie tc_session
        D-->>A: Open Activity
    else Unknown, wrong password or not staff
        S-->>D: 401 unauthorized
        D-->>A: Show the same error
    end
```

### 3.4 First-run setup

```mermaid
sequenceDiagram
    autonumber
    participant A as First admin
    participant D as Dashboard
    participant S as TownCompute service
    participant P as Postgres

    A->>D: Open the dashboard
    D->>S: GET /setup/status
    S->>P: Count staff credentials
    S-->>D: needs_setup true
    D-->>A: Show the setup screen
    A->>D: Organization name, name, email, password
    D->>S: POST /setup
    S->>S: Validate fields and hash the password
    S->>P: Advisory lock, then re-count staff
    alt No staff yet
        S->>P: Insert admin person, credential, org name
        S->>P: Create session
        S-->>D: 200 with session cookie
        D-->>A: Open Activity as admin
    else Setup already done
        S-->>D: 409 setup is already complete
    end
```

### 3.5 Guest invite

```mermaid
sequenceDiagram
    autonumber
    participant A as Staff
    participant D as Dashboard
    participant S as TownCompute service
    participant P as Postgres

    A->>D: Click Make a guest invite
    D->>S: POST /admin/guests
    S->>S: Generate 32 random bytes
    S->>P: Store SHA-256 hash, inviter and expiry
    S-->>D: Return the plaintext code once
    D-->>A: Show the code in a one-time window
    Note over S,P: Redeeming a guest code is not built yet
```

## 4. Data model

The schema comes from `service/migrations/`. `town_settings` and `town_name`
were renamed to `org_settings` and `org_name` in migration 0008; the diagram uses
the current names.

```mermaid
erDiagram
    PEOPLE {
        uuid id PK
        text display_name
        text email UK
        text role
        text staff_role
        timestamptz created_at
    }
    ACCOUNTS {
        uuid id PK
        uuid person_id FK
        text kind
        text status
        timestamptz created_at
        timestamptz grace_started_at
        date reminder_sent_period
    }
    ENCRYPTED_KEYS {
        uuid id PK
        uuid account_id FK
        uuid person_id FK
        text litellm_key_alias
        bytea ciphertext
        bytea nonce
        timestamptz created_at
        timestamptz revoked_at
    }
    ALLOWANCE_LOG {
        uuid id PK
        uuid account_id FK
        date period_start
        bigint amount_cents
        text reason
        timestamptz created_at
    }
    CREDIT_LEDGER {
        uuid id PK
        uuid account_id FK
        bigint delta_cents
        text reason
        text ref
        timestamptz created_at
    }
    ALLOWANCE_DECISIONS {
        uuid id PK
        uuid account_id FK
        timestamptz decided_at
        text kind
        jsonb detail
    }
    USAGE_RECEIPTS {
        uuid id PK
        uuid account_id FK
        text litellm_request_id UK
        text model
        int tokens_in
        int tokens_out
        numeric spend_cents
        text x_lucid_routed_via
        text x_lucid_trust_label
        text x_lucid_receipt_verified
        text x_phase_receipt
        text served_by
        timestamptz created_at
    }
    GUESTS {
        uuid id PK
        uuid invited_by FK
        text code_hash UK
        timestamptz expires_at
        timestamptz redeemed_at
    }
    DAILY_METRICS {
        date day PK
        bigint requests
        bigint tokens
        numeric spend_cents
        bigint peer_routed
    }
    STAFF_CREDENTIALS {
        uuid person_id PK
        text password_hash
        timestamptz created_at
        timestamptz updated_at
    }
    SESSIONS {
        uuid id PK
        uuid person_id FK
        bytea token_hash UK
        timestamptz created_at
        timestamptz expires_at
        timestamptz revoked_at
    }
    STAFF_INVITES {
        uuid id PK
        bytea token_hash UK
        text email
        text role
        uuid created_by FK
        timestamptz created_at
        timestamptz expires_at
        timestamptz used_at
    }
    ORG_SETTINGS {
        boolean id PK
        bigint monthly_allowance_cents
        text mode
        int reminder_at_pct
        int grace_days
        text org_name
        timestamptz updated_at
    }
    OVERFLOW_PROVIDERS {
        uuid id PK
        text kind
        text label
        text base_url
        text model
        text api_version
        boolean enabled
        int priority
        bytea key_ciphertext
        bytea key_nonce
        text key_last4
        text litellm_model_name UK
        uuid updated_by FK
        timestamptz updated_at
    }

    PEOPLE ||--o{ ACCOUNTS : has
    PEOPLE ||--o| STAFF_CREDENTIALS : signs_in_with
    PEOPLE ||--o{ SESSIONS : opens
    PEOPLE ||--o{ STAFF_INVITES : created
    PEOPLE ||--o{ ENCRYPTED_KEYS : holds
    PEOPLE ||--o{ GUESTS : invites
    ACCOUNTS ||--o{ ENCRYPTED_KEYS : owns
    ACCOUNTS ||--o{ ALLOWANCE_LOG : renews
    ACCOUNTS ||--o{ CREDIT_LEDGER : credits
    ACCOUNTS ||--o{ ALLOWANCE_DECISIONS : logs
    ACCOUNTS ||--o{ USAGE_RECEIPTS : records
    OVERFLOW_PROVIDERS }o--o| PEOPLE : updated_by
```

Notes:

- `daily_metrics` exists in the schema but no code writes it in this branch.
- `provider_settings` existed in migration 0005 and was dropped in 0006 when the
  ordered `overflow_providers` table replaced it.
- `encrypted_keys.person_id` is the key used by the injector. Account-level keys
  from step 3 have a null `person_id`.
- A partial unique index allows at most one unrevoked key per person.

## 5. Allowance state machine

The policy is a pure function of account state, organization settings and the
current time. The database layer loads the state, calls the policy, then persists
the result and one row per event in `allowance_decisions`.

```mermaid
stateDiagram-v2
    [*] --> WithinAllowance: period starts, balance > 0
    WithinAllowance --> ReminderSent: spend reaches reminder percent
    ReminderSent --> ReminderSent: more spend, balance > 0
    WithinAllowance --> Grace: balance <= 0
    ReminderSent --> Grace: balance <= 0
    Grace --> WithinAllowance: credit added
    Grace --> Cutoff: grace ends in enforce mode
    Grace --> WouldBlock: grace ends in report only mode
    Cutoff --> WithinAllowance: credit added
    WouldBlock --> WithinAllowance: credit added
    Cutoff --> WithinAllowance: new period
    WouldBlock --> WithinAllowance: new period
```

Rules:

- `balance = allowance + top-up credit - period spend`.
- The period starts on the account's join day; a short month uses its last day.
- Renewal happens once per period and is idempotent.
- The reminder fires once per period, at the configured percentage of allowance
  plus credit, rounded up.
- Grace starts at the first evaluation with a balance at or below zero. Cutoff or
  would-block happens when the grace window ends.
- In enforce mode a cutoff returns HTTP 402 and forwards nothing. In report-only
  mode the request continues and `would_block` is recorded.

## 6. Provider sync to LiteLLM

```mermaid
sequenceDiagram
    autonumber
    participant A as Admin
    participant D as Dashboard
    participant S as TownCompute service
    participant P as Postgres
    participant G as LiteLLM

    A->>D: Save an enabled provider
    D->>S: POST or PUT /admin/overflow
    S->>S: Validate kind, URL, model and key rules
    S->>S: Encrypt the new key with AES-256-GCM
    S->>P: Insert or update overflow_providers
    S->>G: GET /model/info
    S->>G: Delete an old deployment with the same name
    S->>G: POST /model/new with overflow name and params
    S->>P: Load all unrevoked person keys
    loop Each active key
        S->>G: GET /key/info
        S->>G: POST /key/update with the enabled overflow names
    end
    S-->>D: Return the saved provider without its key
```

Provider parameters by kind:

| Kind | LiteLLM model | Extra parameters |
| --- | --- | --- |
| `coop` | `openai/<model>` | `api_base`, `api_key` |
| `ollama` | `ollama_chat/<model>` | `api_base`, optional `api_key` |
| `openai_compatible` | `openai/<model>` | `api_base`, optional `api_key` |
| `azure_openai` | `azure/<deployment>` | `api_base`, `api_version`, `api_key` |

Each provider is registered under `overflow-<8 hex>`. The migrated co-op row kept
`coop-overflow`. The service deletes the deployment when a provider is disabled
or removed, and prunes its name from every active person key.

### Local-only mode

`org_settings.local_only` (or `TOWNCOMPUTE_LOCAL_ONLY=1`, which pins it on)
makes the injector add `X-Lucid-Local-Only: 1` to every request as LiteLLM's
per-request `extra_headers`, add no fallbacks, refuse non-`lucid-*` models with
HTTP 403, and remove the backup deployments the service owns from the gateway.
Usage rows then record `served_by = 'lucid'` and `x_lucid_routed_via = 'local'`.
Nothing the service or LiteLLM sends during a chat leaves the machine.

## 7. Deployment view

### Today: one machine

```mermaid
flowchart TB
    subgraph Machine["One organization machine"]
        PG[("Postgres 5544")]
        LL["LiteLLM 4100"]
        LU["LUCID 11435"]
        SV["Service 8090"]
        DA["Dashboard dev 5173"]
        LC["LibreChat 3091"]
        MG[("MongoDB 27018")]
    end
    Users["Staff and members<br/>on the local network or localhost"]
    Net["Backup providers<br/>over the internet"]

    Users --> DA
    Users --> LC
    DA --> SV
    LC --> SV
    SV --> PG
    SV --> LL
    LL --> LU
    LL -.-> Net
    LC --> MG
```

All ports bind to localhost. This is a developer setup started by hand. There is
no installer and no service manager.

### Later: a circle of machines

```mermaid
flowchart LR
    Hub["Hub machine<br/>service + LiteLLM + LUCID"]
    M1["Member machine 1<br/>LUCID peer"]
    M2["Member machine 2<br/>LUCID peer"]
    M3["Member machine 3<br/>LUCID peer"]
    Coop["Inference Co-op<br/>overflow"]

    Hub <-->|"signed receipts"| M1
    Hub <-->|"signed receipts"| M2
    Hub <-->|"signed receipts"| M3
    Hub -.->|"fallback"| Coop
```

LUCID's trusted circle spreads work across machines the organization controls.
The gateway only talks to the LUCID on its own machine; LUCID handles peer
routing. This split is why the gateway does not need to know the circle.

## 8. Security model

| Asset | Protection |
| --- | --- |
| Staff passwords | Argon2id PHC hashes |
| Session tokens | 32 random bytes; only SHA-256 hash stored; `HttpOnly`, `SameSite=Strict`, 8-hour cookie |
| Person keys and provider keys | AES-256-GCM with a 32-byte key and 12-byte nonce; provider rows keep only the last four characters in clear text |
| Staff invites and guest codes | 32 random bytes; only SHA-256 hash stored; single use; 7-day default |
| Injector access | Bearer app token plus a known `X-TownCompute-User` email |
| Key material exposure | No route returns a key; the dashboard shows only existence and last four characters |
| Network exposure | All parts bind to localhost; LUCID refuses non-local addresses |
| Non-staff login | Rejected with the same 401 as a wrong password |

Trust boundaries:

- **Browser to service:** cookie-authenticated staff requests, or app-token plus
  member-email injector requests.
- **Service to LiteLLM:** master key for admin calls, the member's key for chat.
- **LiteLLM to LUCID:** a local API key, over loopback.
- **LiteLLM to backup providers:** the provider's key, over the network.

A backup provider sees the prompt in plain text. So does a LUCID peer that serves
a request. For material that must not leave the machine, turn on local-only mode:
it sends no fallbacks and marks every request so LUCID stays local.

## 9. Failure modes

| Failure | Effect | Behaviour |
| --- | --- | --- |
| LUCID down or busy | Local model unavailable | LiteLLM tries enabled fallbacks in order |
| All providers fail | No answer | LiteLLM returns an error; the service returns 502 or the upstream status |
| LiteLLM down | No chats or admin calls | Injector returns 502; key creation and spend checks fail |
| Postgres down | Service cannot start or serve | Startup fails; running requests error |
| Receipt write fails | Usage row missing | Logged; the chat still succeeds |
| Spend lookup fails | Allowance check has no spend | Treated as 0, so the request is not blocked |
| Account over limit | Cutoff | HTTP 402 in enforce mode; allowed in report-only |
| Unknown member email | No key | HTTP 403 `unknown user` |
| Member has no key | No key | HTTP 403 `user has no key` |
| App token wrong | Injector refuses | HTTP 401 `bad app token` |
| LUCID rejects a field | Request fails | Client must stop sending Ollama-only fields |
| Provider key wrong | Fallback fails | Test connection shows wrong key or the HTTP status |

Design choice: failures in bookkeeping (receipts, spend lookup) are fail-open so
they do not take down chats. Failures in identity and allowance enforcement are
fail-closed.

## 10. Decisions and why

The design follows the plan in
[docs/community-ai-plan-v3.md](community-ai-plan-v3.md).

| Decision | Why |
| --- | --- |
| Keep the gateway (LiteLLM) instead of writing one | It already handles keys, budgets, spend and provider adapters. Pinning one version keeps behaviour predictable. |
| Write the service in Rust with Postgres | One binary, strong typing, and the same database the rest of the stack uses. |
| Run LUCID as-is | It already does peer-to-peer inference and signed receipts. Forking it would add maintenance and licensing work. |
| Store keys encrypted, never return them | A database leak should not expose usable gateway keys. |
| Port the co-op's allowance model | It is proven in production: join-day renewal, top-up credit, a report-only switch, one reminder, grace, cutoff. |
| Log every allowance decision | Report-only mode is only useful if you can review what enforcement would have done. |
| Make fallbacks a request-level list | LiteLLM already supports ordered fallbacks; the service only has to name the enabled providers. |
| Read receipts from response headers | LUCID emits them; saving them with the usage row ties every metered request to evidence. |
| Bind everything to localhost | The hub is meant to run on organization hardware, not as a public service. |
| Keep the co-op routes as an adapter | Existing clients keep working while the dashboard moves to the general provider list. |

## 11. What is not built yet

| Item | State |
| --- | --- |
| Guest invite redemption | Only creation and listing exist. No redeem endpoint or page. |
| Daily metrics and energy estimates | `daily_metrics` table exists; no writer in this branch. The step-10 work is not merged here. |
| Installers for Windows, macOS and Linux | Plan step 12. Not built. |
| Member sign-in for the chat page | Library-card and member accounts on the chat page are planned, not built. |
| A member-facing dashboard | Members use the chat page only. |
| Scheduled jobs | Membership sweep, service sync and daily snapshot are not in this branch. |
| VS Code Copilot plugin | Plan step 10; not built. |

## 12. Known limits

- LUCID is not a drop-in replacement for every Ollama client. It rejects
  `think`, `keep_alive` and `num_ctx`. Clients that require them, such as
  CivicCast Brief, do not work today.
- `X-Lucid-Receipt-Verified` appears only on peer-routed answers. Local answers
  have no verified receipt.
- The live allowance check can use LiteLLM's lifetime per-key spend, while the
  allowance listing uses period-scoped `usage_receipts`. Expect the two numbers
  to differ until the live check moves to recorded usage.
- Cost figures come from LiteLLM's configured pricing. They are estimates of what
  a provider charges, not an invoice.
- The current setup is a developer setup. There is no installer, service manager
  or upgrade path for non-technical operators.
