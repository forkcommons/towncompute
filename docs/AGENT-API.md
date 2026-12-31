# TownCompute Agent API & MCP Reference

TownCompute implements the [ForkCommons Agent-Ready Standard v1.0](https://github.com/forkcommons/.github/blob/main/docs/AGENT-READY-STANDARD.md).

**Not in release `0.2.0`.** Of everything on this page, `0.2.0` has only
`GET /health`. The rest is on `main` for a later release.

- **Release `v0.2.0`:** `install-manifest.json` in this repository describes its
  downloads (Level **1**, agent-installable).
- **`main` (a later release):** adds `/robots.txt`, `/llms.txt`,
  `/api/public/*`, `/agent/mcp`, `Settings -> Agent access` and `doctor --json`.

## Public Discovery Endpoints (Unauthenticated, Read-Only)

Discovery content endpoints (`/llms.txt`, `/api/public/info`, `/api/public/openapi.json`) respect the operator's `public_agents` policy and polite per-IP rate limiting (60 requests/minute, using `TOWNCOMPUTE_TRUSTED_PROXIES` for forwarded headers). `/health` and `/robots.txt` are intentionally un-rate-limited so liveness probes and crawler policy checks always respond quickly.

| Endpoint | Method | Default | Purpose |
| --- | --- | --- | --- |
| `/health` | `GET` | `200 OK` | Deterministic JSON liveness check (`{"status":"ok"}`). |
| `/robots.txt` | `GET` | `200 OK` | Crawler rules plus `Content-Signal` header matching policy (`ai-train=no, search=yes, ai-input=yes` by default). |
| `/llms.txt` | `GET` | `200 OK` | Plain Markdown summary of the hub, policy, public endpoints, and human-only gates (`403` when `public_agents` is off). |
| `/api/public/info` | `GET` | `200 OK` | Structured public metadata (zero PII, zero private routes; `403` when `public_agents` is off). |
| `/api/public/openapi.json` | `GET` | `200 OK` | OpenAPI `3.1.0` schema covering **only** the five public and health endpoints above (`403` when `public_agents` is off). |

## Rate-Limit Headers

Rate-limited public discovery endpoints (`/llms.txt`, `/api/public/info`, `/api/public/openapi.json`) and `/agent/mcp` responses include:
- `X-RateLimit-Limit`
- `X-RateLimit-Remaining`
- `X-RateLimit-Reset`

Requests over the limit receive `429 Too Many Requests` with `Retry-After` (seconds).

## Hard Human-Only Gates

Any request carrying a `tc_agent_` Bearer token (case-insensitive, including repeated spaces or tabs after `Bearer`) on **any route other than `POST /agent/mcp`** is immediately rejected with `403 Forbidden`:

```json
{
  "error": "agent tokens cannot access human-only endpoints",
  "code": "human_only_gate"
}
```

Member `tc_` tool keys on `/v1/*` are unaffected.

## Delegated MCP Endpoint (`POST /agent/mcp`)

- **Default:** Disabled (`403 delegated_agents_disabled`). Enable under **Settings → Agent access** (`Allow delegated agent tokens (MCP)`).
- **Authentication:** `Authorization: Bearer tc_agent_...` (SHA-256 hashed on disk, compared in constant time). Missing, invalid, expired, or revoked tokens return `401` with `WWW-Authenticate: Bearer realm="towncompute-agent-mcp"`.
- **Audit fields:** Authenticated calls (excluding `ping` and `429` rate-limit rejections, which stay in bounded in-memory counters to prevent audit eviction floods) persist `{ id, timestamp, token_id, token_name, method, path_or_tool, outcome, status_code }` (newest 500 kept).
- **Body limit:** `64 KiB`.
- **Rate limit:** Per-token sliding window (`1–600` requests/minute, monotonic clock).
- **Protocol:** Streamable HTTP JSON-RPC `2.0` (`protocolVersion: "2025-03-26"`).

### Supported Methods

| Method | Scope | Notes |
| --- | --- | --- |
| `initialize` | any valid token | Returns protocol version, capabilities, and server info. Logged to audit log. |
| `notifications/initialized` | any valid token | Returns `202 Accepted`. |
| `ping` | any valid token | Returns `{}`. Increments in-memory `ping_count` only (never evicts audit logs). |
| `tools/list` | any valid token | Returns only tools authorized by the token's scopes. Logged to audit log. |
| `tools/call` | tool scope | Runs a read-only zero-PII tool and logs the outcome after serializing output. Missing scope returns JSON-RPC error `-32003`. |

### Read-Only MCP Tools

| Tool | Required Scope | Data Returned |
| --- | --- | --- |
| `towncompute_public_info` | `read:health` | Product, version, organization name, standard level, policy. |
| `towncompute_health_summary` | `read:health` | Service status, version, `database_reachable`, `local_only_forced`, `tls_configured`, policy. |
| `towncompute_models_summary` | `read:models` | `default_model`, `local_only_forced`, `web_search_configured`. |
| `towncompute_usage_summary` | `read:usage` | `database_reachable`, `active_accounts`, `total_requests_30d` (zero emails, names, or chat text). |

### Example Request

```bash
curl -sS -X POST http://127.0.0.1:8090/agent/mcp \
  -H "Authorization: Bearer tc_agent_YOUR_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"towncompute_health_summary"}}'
```

## Operator Admin Endpoints (Human Admin Session Only)

All endpoints below require a signed-in **admin** session cookie (`tc_session`), satisfy same-origin CSRF checks, and obey the two-step sign-in rule. `tc_agent_` Bearer tokens are unconditionally blocked with `403 human_only_gate`.

| Endpoint | Method | Purpose |
| --- | --- | --- |
| `/admin/agent-access` | `GET` | Return current policy, corruption flag, token metadata (no secrets), recent audit entries (up to 500), in-memory rejected counters, and `ping_count`. |
| `/admin/agent-access/policy` | `PUT` | Update `public_agents`, `ai_training`, and `delegated_agents` (strict JSON; unknown fields rejected). |
| `/admin/agent-access/tokens` | `GET` | List token metadata (label, prefix, scopes, rate limit, expiry, revocation status). |
| `/admin/agent-access/tokens` | `POST` | Mint a scoped token (`label`, `scopes`, `ttl_seconds` 60–315360000, `rate_limit_rpm` 1–600). Plaintext returned once (`201 Created`, `Cache-Control: no-store`). |
| `/admin/agent-access/tokens/{id}` | `DELETE` | Immediately revoke a token by UUID. |
| `/admin/agent-access/audit` | `GET` | Return persisted authenticated audit entries, `rejected_summary`, `ping_count`, and `corrupt_state`. |

## Diagnostic CLI

```bash
towncompute-service doctor --json
towncompute-service doctor --json --skip-db
```

Non-mutating check covering `BIND_ADDR` syntax, whether `TOWNCOMPUTE_KEY_ENC_KEY` is set, 3-second database reachability (unless `--skip-db` is passed), and `agent-access.json` integrity. Never prints secrets and never writes backup files. Exits `0` only when all checked conditions pass, and `1` otherwise. Note: `install-manifest.json` keeps `doctor_command: null` until the release shipping `doctor --json` is published.

## Storage & Fail-Closed Guarantees

- Sidecar file: `<TOWNCOMPUTE_DATA_DIR>/agent-access.json` (override with `TOWNCOMPUTE_AGENT_ACCESS_PATH`).
- Not created on read-only startup when missing; defaults are `public_agents: true`, `ai_training: false`, `delegated_agents: false`.
- Metadata/permission errors on the sidecar path never fall back to defaults — they fail **closed** and cause `doctor --json` to exit `1`.
- Protected by an in-process I/O lock (separate from in-memory counters and offloaded via `spawn_blocking`) plus cross-process file lock (`agent-access.json.lock`), with atomic `0600` temp-file writes on Unix.
- Strict schema validation (`deny_unknown_fields`); corrupt or wrong-typed files are backed up once to `agent-access.json.corrupt-<unix_ms>-<hash12>` and fail **closed** (all access off). Mutating writes refuse to overwrite a corrupt file if backup creation fails.
- Transient I/O errors never overwrite valid state from stale memory and never trigger quarantine backups.
- Unauthenticated probes, `ping` calls, and `429` rate-limit rejections update bounded in-memory counters only (zero disk churn).
