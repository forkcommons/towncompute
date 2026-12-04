# TownCompute

TownCompute is a community AI utility hub that any organization can run. A town,
library, co-op or nonprofit can offer members a private chat page without sending
their words to a big AI company. Local machines answer first; paid backup providers
answer only when they cannot.

The project is early. The service, its own chat router, the staff dashboard and
the member chat page work in a developer setup. There are no installers yet, and
a few parts are still being built. This README says plainly what works today and
what does not.

## Who it is for

- **Staff and administrators** who run the hub and need to add members, make chat
  keys, set allowances and watch spending. Start with the
  [non-technical manual](docs/manual/01-new-users-non-technical.md).
- **Operators and developers** who install and run the parts. Start with the
  [technical manual](docs/manual/02-new-users-technical.md).
- **Anyone evaluating the project** who wants the design. Read the
  [architecture document](docs/architecture.md).

Full manual index: [docs/manual/README.md](docs/manual/README.md).

## What works today

| Part | State |
| --- | --- |
| Staff sign-in, first-run setup, staff invites and roles | Works |
| Member sign-in: one-time invite link, password, guest code | Works |
| People and member accounts, one chat key per person | Works |
| Guest invites: create, redeem and chat | Works |
| Monthly allowance: renewal, top-up credit, reminder, grace, cutoff | Works |
| Report-only and enforce modes | Works |
| Usage receipts with the four LUCID headers | Works |
| Backup providers: Inference Co-op, Ollama, OpenAI-compatible, Azure OpenAI | Works in the dashboard and router |
| Staff dashboard screens | Works |
| Local LUCID inference and peer routing | Works when LUCID is installed separately |
| Members' chat page (built into the dashboard app) | Works: streaming answers, Markdown, receipts, chat history |
| Staff chat page from the dashboard | Works |
| Daily metrics, energy estimates, VS Code plugin | In progress (plan step 10) |
| Local-only mode: no backup providers, every chat stays on the machine | Works (plan step 11) |
| Windows, macOS and Linux installers | Not built (plan step 12) |

Today's setup is a **developer setup**. You start Postgres, LUCID, LiteLLM, the
service and the dashboard by hand. Do not describe installers as available: they
do not exist yet.

## Parts

```mermaid
flowchart LR
    Member["Member<br/>chat page (LibreChat)"]
    Staff["Staff<br/>dashboard"]
    Service["TownCompute service<br/>Rust + Postgres"]
    Gateway["LiteLLM gateway<br/>keys, budgets, routing"]
    Local["LUCID<br/>local machines and peers"]
    Backup["Backup providers<br/>Co-op, Ollama,<br/>OpenAI-compatible, Azure"]

    Member -->|"chat request"| Service
    Staff -->|"manage people, keys,<br/>allowance, providers"| Service
    Service -->|"person's key"| Gateway
    Gateway -->|"local model"| Local
    Gateway -.->|"fallback in order"| Backup
    Local -.->|"signed receipts"| Gateway
```

- **LUCID** is a separate peer-to-peer inference project. It runs as-is and is
  licensed AGPL-3.0-or-later.
- **LiteLLM 1.112.1** is the gateway. It holds keys, budgets and spend, and it
  routes to LUCID or a backup provider. It is installed as-is with `uv`.
- **TownCompute service** is the Rust + Postgres backend in `service/`. It owns
  people, accounts, allowances, encrypted keys and the key injector.
- **Staff dashboard** is the React/TypeScript app in `dashboard/`.
- **LibreChat** is the members' chat page, installed as-is.

## Developer quick start

These commands match the current developer setup. You need Rust, Node 22 with
pnpm, Postgres 18, `uv`, LiteLLM and LUCID already installed. The gateway scripts
and an example config live in [`deploy/dev/`](deploy/dev/).

1. **Start Postgres, LUCID and LiteLLM.** From PowerShell:

   ```powershell
   .\deploy\dev\start-gateway.ps1
   ```

   *Backward compatibility:* the script's `-Root` defaults to
   `C:\dev\towncompute-gateway`, so an existing beside-the-repo copy still
   works; `deploy/dev/README.md` explains the layout.

   This starts Postgres on `127.0.0.1:5544`, LUCID on `127.0.0.1:11435` and
   LiteLLM on `127.0.0.1:4100`. It is idempotent: a port already listening is
   left alone. Redirect its output to a file rather than piping it; LiteLLM
   prints a Unicode banner and needs UTF-8.

2. **Configure the service.** Copy the example values into `.env` in the repo
   root and fill them in. Variable names only:
   `DATABASE_URL`, `LITELLM_BASE_URL`, `LITELLM_MASTER_KEY`,
   `TOWNCOMPUTE_KEY_ENC_KEY`, `TOWNCOMPUTE_APP_TOKEN`, `BIND_ADDR`,
   `LITELLM_DEFAULT_MODEL`, `TOWNCOMPUTE_COOKIE_SECURE`. Never commit `.env`.

3. **Run the service.** It applies migrations at startup.

   ```sh
   cd service
   cargo run
   ```

   The code default bind is `127.0.0.1:8080`. The developer setup uses
   `BIND_ADDR=127.0.0.1:8090` so the dashboard proxy can point at it.

4. **Create the first staff account.** Open the dashboard and use the first-run
   setup screen, or create one from the command line:

   ```sh
   TOWNCOMPUTE_NEW_STAFF_PASSWORD='choose-a-password' \
     cargo run --manifest-path service/Cargo.toml -- \
     create-staff --email you@example.org --name "Your Name"
   ```

5. **Run the dashboard.**

   ```sh
   cd dashboard
   pnpm install
   pnpm dev
   ```

   Open http://127.0.0.1:5173. The dev server proxies `/auth`, `/admin`,
   `/setup` and `/v1` to the service on port 8090, so the session cookie stays
   same-origin.

6. **Stop the stack.**

   ```powershell
   .\deploy\dev\stop-gateway.ps1 -KeepPostgres
   ```

Checks: `cd service && cargo test`; `cd dashboard && pnpm typecheck && pnpm lint && pnpm test`.
End-to-end tests need the service and `towncompute_dev`; see
[dashboard/README.md](dashboard/README.md).

## Repository layout

```
service/            Rust service (axum, sqlx, Postgres)
  src/              routes, auth, allowance, providers, crypto
  migrations/       SQL migrations, applied at startup
  tests/            integration tests (most need a test database)
dashboard/          React/TypeScript staff dashboard (Vite)
  src/              screens and API client
  e2e/              Playwright tests
docs/               user manual and architecture
  manual/           non-technical, technical and FAQ
  architecture.md   diagrams, data model, request flows
deploy/             developer setup scripts and examples
  dev/              gateway start/stop scripts, litellm.yaml.example
```

## License

TownCompute is free software under the **GNU Affero General Public License
v3.0 or later** (AGPL-3.0-or-later). The full text is in [LICENSE](LICENSE).
If you change TownCompute and let other people use it over a network, the AGPL
requires you to offer them your changed source. [NOTICE](NOTICE) lists the
third-party parts it bundles or depends on and their licenses.

## Acknowledgements

The account, allowance, key-injector and guest designs follow the Inference
Cooperative's member portal, as described in
[docs/community-ai-plan-v3.md](docs/community-ai-plan-v3.md). No co-op code was
copied. LUCID is Michael Sitarzewski's project. LiteLLM and LibreChat are
upstream open-source projects used as-is.

Built with AI coding assistants; designed, reviewed and tested by people.
