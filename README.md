# TownCompute

TownCompute is a community AI utility hub that any organization can run. A town,
library, co-op, nonprofit or school can give its members a private chat page
without sending their words to a big AI company. Local machines answer first;
paid backup providers answer only when they cannot.

The project is early. The service, its own chat router, the staff dashboard, the
member chat page and the seven-step setup wizard work today. A Windows installer
is built and Sandbox-tested but is unsigned and **not published**; a Linux
package (.deb for Ubuntu/Debian) is built and tested in CI but **not published**;
a macOS package (.pkg, Apple Silicon) is built and tested in CI, and a signed,
notarized copy is produced by the separate signing workflow, but **not
published**. This README says plainly what
works today and what does not.

| Member chat | Staff dashboard | System status |
| --- | --- | --- |
| ![Member chat page with a streamed answer and the "Answered on" receipt line](docs/img/chat.png) | ![Staff dashboard People screen with staff, guests and members and their status](docs/img/people.png) | ![Staff System status screen checking the database, AI, email, disk, backups and HTTPS](docs/img/status.png) |

## Who it is for

- **Staff and administrators** who run the hub and need to add members, make
  invites, set allowances and watch spending. Start with the
  [non-technical manual](docs/manual/01-new-users-non-technical.md).
- **Operators and developers** who install and run the parts. Start with the
  [technical manual](docs/manual/02-new-users-technical.md).
- **Anyone evaluating the project** who wants the design. Read the
  [architecture document](docs/architecture.md).
- **Organizations planning a trial** can use the [pilot kit](docs/pilot/README.md).

Full manual index: [docs/manual/README.md](docs/manual/README.md).

## What works today

| Part | State |
| --- | --- |
| One sign-in for staff, members and guests; staff land on the dashboard, everyone else on the chat page | Works |
| Member chat page: streamed answers, Markdown, receipt line, chat history, English/Spanish | Works |
| Member sign-in: one-time invite link, password, guest code | Works |
| Privacy notice at first sign-in, edited by staff in English and Spanish | Works |
| People: add a member, pending invites, pause, restore, remove; tool keys for apps | Works |
| Guest invites: create, redeem and chat | Works |
| Monthly allowance: renewal, top-up credit, reminder, grace, cutoff, report-only or enforce | Works |
| Backup providers: Inference Co-op, Ollama, OpenAI-compatible, Azure OpenAI, in a priority order | Works in the dashboard and router |
| Local-only mode: no backup providers, every chat stays on the machine | Works |
| Usage receipts with the four LUCID headers | Works |
| Staff dashboard screens: Activity, People, Guest invites, Monthly allowance, Backup AI providers, Your machines, System status, Problem reports, Security, Staff, Staff activity, Records, Settings | Works |
| Your machines: GPU, memory and disk, installed models, choose the model, download another, join other computers | Works |
| System status: checks each part, shows recent alerts, emails staff when something breaks or is fixed | Works when email is set up |
| "Report a problem" for members and staff, with a Problem reports page | Works |
| Backups: nightly copy, **Back up now**, **Check this backup** | Works |
| Settings: open the setup wizard again, Email/SMTP, member notice editor, backups | Works |
| Seven-step setup wizard, with HTTPS from your certificate or a test certificate | Works |
| Local LUCID inference | Works when LUCID is installed |
| Web search: automatic, with a Sources list under the answer; the hub's own SearXNG, at most 30 searches a minute | Works on a hub made with an installer, or with `TOWNCOMPUTE_SEARCH_URL` set; local-only mode turns it off |
| Engine choice: CUDA (Windows, NVIDIA driver with CUDA 13.5 or newer) or Vulkan; Vulkan or CPU on Linux; Metal on macOS | Works; picked at install; after an NVIDIA driver update, run the installer again to re-check |
| Daily totals and energy estimates on Activity | Works (energy is an estimate from published measurements, 0.525 Wh per 1,000 answer tokens; Husom et al., arXiv 2407.16893) |
| Automatic HTTPS certificates (ACME) | Works with Let's Encrypt: port 80 (http-01) or Hostinger DNS (dns-01) |
| Records screens: retention setting UI, export, delete on request | Works: Settings > Records, People actions, read-only records log |
| Staff two-factor sign-in, lockout and audit log | Works: Security screen and the staff activity log |
| Updates from the dashboard | Works |
| Support bundle | Works |
| Windows installer | Built and Sandbox-tested; unsigned and not published |
| Linux package (.deb, Ubuntu/Debian) | Built and tested in CI; not published |
| macOS package (.pkg, Apple Silicon) | Built and tested in CI; signed and notarized by Apple (Accepted); not published |
| Developer setup in `deploy/dev` | Works |

## Not built yet

| Part | State |
| --- | --- |
| Automatic HTTPS with a DNS provider other than Hostinger | Not built; use the port 80 http-01 challenge or Hostinger DNS |
| Library-card sign-in | Not built |

Today's supported way to run TownCompute without an installer is a **developer
setup**. You start Postgres, LUCID, the service and the dashboard by hand. The
Windows installer is built from this repository by `deploy\windows\build.ps1`
and the Linux package by `deploy/linux/build-deb.sh`, but neither is signed or
published; do not treat them as a general release yet.

## Try it

Installers are **not published yet**, so there is no download link to give you.
To try TownCompute today, use the developer setup below. It needs Rust, Node 22
with pnpm, Postgres 18 and LUCID already installed.

1. **Start Postgres and LUCID.** From PowerShell:

   ```powershell
   .\deploy\dev\start-gateway.ps1
   ```

   This starts Postgres on `127.0.0.1:5544` and LUCID on `127.0.0.1:11435`. The
   script is idempotent: a port already listening is left alone.
   `deploy/dev/README.md` explains the layout. The `-Root` default keeps an
   existing beside-the-repo copy working.

2. **Configure the service.** Create `.env` in the repo root. Variable names:
   `DATABASE_URL`, `TOWNCOMPUTE_KEY_ENC_KEY`, `BIND_ADDR`,
   `TOWNCOMPUTE_DEFAULT_MODEL`, `TOWNCOMPUTE_LUCID_URL`,
   `TOWNCOMPUTE_COOKIE_SECURE`, and optionally `TOWNCOMPUTE_DATA_DIR` and
   `TOWNCOMPUTE_PG_BIN_DIR` for backups, and `TOWNCOMPUTE_SEARCH_URL` (a
   SearXNG server) with `TOWNCOMPUTE_SEARCH_PLAN_MODEL` for web search. Never commit `.env`.

3. **Run the service.** It applies migrations at startup.

   ```sh
   cd service
   cargo run
   ```

   The code default bind is `127.0.0.1:8080`. The developer setup uses
   `BIND_ADDR=127.0.0.1:8090` so the dashboard proxy can point at it.

4. **Create the first staff account.** Open the dashboard and use the first-run
   setup screen (the same screen starts the seven-step setup wizard), or create
   one from the command line:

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
   `/setup`, `/me` and `/v1` to the service on port 8090, so the session cookie
   stays same-origin.

6. **Stop the stack.**

   ```powershell
   .\deploy\dev\stop-gateway.ps1 -KeepPostgres
   ```

Checks: `cd service && cargo test`; `cd dashboard && pnpm typecheck && pnpm lint
&& pnpm test`. End-to-end tests need the service and `towncompute_dev`; see
[dashboard/README.md](dashboard/README.md).

## Quick links

- **Manual:** [index](docs/manual/README.md) ·
  [for staff, no terminal](docs/manual/01-new-users-non-technical.md) ·
  [for operators](docs/manual/02-new-users-technical.md) ·
  [questions and answers](docs/manual/03-faq.md)
- **Pilot:** [pilot kit](docs/pilot/README.md) ·
  [pilot plan](docs/pilot/pilot-plan-template.md) ·
  [records worksheet](docs/pilot/records-worksheet.md)
- **Design:** [architecture](docs/architecture.md) ·
  [community AI plan](docs/community-ai-plan-v3.md)
- **Contributing:** open an
  [issue](https://github.com/forkcommons/towncompute/issues) or send a pull
  request
- **License:** [AGPL-3.0-or-later](LICENSE) · [third-party notices](NOTICE)

## Parts

```mermaid
flowchart LR
    Member["Member<br/>chat page"]
    Staff["Staff<br/>dashboard"]
    Service["TownCompute service<br/>Rust + Postgres<br/>router, sign-in, allowance"]
    Local["LUCID on this computer<br/>local machines and peers"]
    Backup["Backup providers<br/>Co-op, Ollama,<br/>OpenAI-compatible, Azure"]
    Search["SearXNG on this computer<br/>web search, loopback only"]

    Member -->|"chat request"| Service
    Staff -->|"manage people,<br/>allowance, providers"| Service
    Service -->|"local first"| Local
    Service -.->|"fallback in order"| Backup
    Service -->|"search phrases"| Search
    Local -.->|"receipt headers"| Service
```

- **LUCID** is a separate peer-to-peer inference project (our fork, commit
  `a45561d`). It runs as-is and is licensed AGPL-3.0-or-later. The Windows,
  Linux and macOS installers bundle `lucidd` and its llama.cpp runtime.
- **SearXNG** is the private search server a hub uses for web search. The
  installers bundle a pinned copy with its own Python; it listens on loopback
  only. The service plans each search, reads the pages and shows the sources.
  See [docs/architecture.md](docs/architecture.md).
- **TownCompute service** is the Rust + Postgres backend in `service/`. It owns
  people, accounts, allowances, encrypted keys, chat routing and the receipt
  fields. It routes chats itself; there is no separate gateway.
- **Staff dashboard** and the **member chat page** are one React/TypeScript app
  in `dashboard/`. The service serves the built app, so members and staff use one
  address.
- **LiteLLM** and **LibreChat** were used in earlier versions. The current
  service does not use them.

## Repository layout

```
service/            Rust service (axum, sqlx, Postgres)
  src/              routes, auth, allowance, providers, crypto
  migrations/       SQL migrations, applied at startup
  tests/            integration tests (most need a test database)
dashboard/          React/TypeScript staff dashboard (Vite)
  src/              screens and API client
  e2e/              Playwright tests
docs/               user manual, architecture, pilot kit and screenshots
  manual/           non-technical, technical and FAQ
  pilot/            pilot plan, quick-starts, records worksheet, usability test
  architecture.md   diagrams, data model, request flows
deploy/             developer setup scripts and installers
  dev/              start/stop scripts
  windows/          Windows installer build and scripts
  linux/            Linux .deb build
  macos/            macOS .pkg build
  searxng/          pins, settings and locked packages for the bundled search server
  tests/            installer and script tests
website/            landing page (static HTML and CSS)
```

## License

TownCompute is free software under the **GNU Affero General Public License
v3.0 or later** (AGPL-3.0-or-later). The full text is in [LICENSE](LICENSE).
If you change TownCompute and let other people use it over a network, the AGPL
requires you to offer them your changed source. [NOTICE](NOTICE) lists the
third-party parts it bundles or depends on and their licenses.

## Credits

The account, allowance, key-injector and guest designs follow the Inference
Cooperative's member portal, as described in
[docs/community-ai-plan-v3.md](docs/community-ai-plan-v3.md). No co-op code was
copied. LUCID is Michael Sitarzewski's project. Earlier versions used LiteLLM
and LibreChat; the current service routes chats itself and serves its own chat
page.

Built with AI coding assistants; designed, reviewed and tested by people.
