# TownCompute on macOS (Apple Silicon .pkg)

A `.pkg` for Apple Silicon Macs that installs the whole hub: the TownCompute
service (dashboard and chat page), LUCID (`lucidd` plus the llama.cpp
`llama-server` with Metal), PostgreSQL 17, the launchd daemons (PostgreSQL,
service, LUCID and web search), and the configuration. A hub needs nothing else
installed: no Homebrew and no command to type after the installer finishes.

The release file, `TownCompute-0.1.15-arm64.pkg` on the
[v0.1.15 release page](https://github.com/forkcommons/towncompute/releases/tag/v0.1.15),
is Developer ID signed and notarized by Apple. The `.pkg` this repository's
build script makes is **unsigned and not notarized**, so Gatekeeper warns on
it. Signing and notarization run in a separate public
repository, [scottconverse-apps/towncompute-macos-signing](https://github.com/scottconverse-apps/towncompute-macos-signing):
it takes the unsigned package, signs every Mach-O binary with an Apple
Developer ID, notarizes with Apple, staples the ticket and uploads
`TownCompute-<version>-arm64-signed.pkg` as a workflow artifact. The release package is the signed, notarized output of that workflow.

`build-hosted.sh` builds everything from source in one command and must run on
macOS with rustup, node and pnpm available. `.github/workflows/mac-package.yml`
runs it on an Apple Silicon runner and tests install, setup, restart, uninstall,
reinstall and purge on the same runner. Nothing is built on Windows.

## Build

```sh
deploy/macos/build-hosted.sh <version> <out_dir>
```

It builds the service (`cargo`), the dashboard (`pnpm`), `lucidd` from the
pinned LUCID commit, and fetches the pinned llama.cpp runtime after checking its
sha256. It writes `BUILD-PROVENANCE.txt` (version, source commit, source ref)
into the payload, then calls `build-pkg.sh`.

The output is `<out_dir>/TownCompute-<version>-arm64.pkg` and `SHA256SUMS`.

`build-pkg.sh` can still be run alone on parts built elsewhere:

```sh
deploy/macos/build-pkg.sh \
  --service       build/towncompute-service \
  --dashboard     build/dashboard \
  --lucidd        build/lucidd \
  --llama-runtime build/llama-runtime \
  --out           build/macos
```

The inputs are:

| Argument | What it is |
| --- | --- |
| `--service` | The release `towncompute-service` binary. |
| `--dashboard` | The built dashboard directory (must contain `index.html`). |
| `--lucidd` | The release `lucidd` binary from our fork. |
| `--llama-runtime` | A directory holding `llama-server` and its dylibs. |
| `--licenses` | Optional third-party license texts (default `deploy/windows/licenses`). |
| `--searxng-cache` | Optional cache for the pinned SearXNG and CPython archives (default `build/searxng-cache`). The build downloads them from `deploy/searxng/pins.env` and checks every SHA-256. |
| `--provenance` | Optional file copied into the payload as `BUILD-PROVENANCE.txt`. |
| `--out` | Output directory (default `build/macos`). |
| `--version` | Optional; defaults to the version in `service/Cargo.toml`. |

## What the package installs

Program files live under `/usr/local/towncompute`, the conventional place for
locally installed Unix software on macOS. `/Applications` is for GUI apps and
would put a service with no window in the wrong place.

| Path | Contents |
| --- | --- |
| `/usr/local/towncompute/service/towncompute-service` | The Rust service. |
| `/usr/local/towncompute/dashboard/` | The built dashboard (the service serves it). |
| `/usr/local/towncompute/lucid/lucidd` | LUCID. |
| `/usr/local/towncompute/lucid/runtime/` | `llama-server` and its dylibs. |
| `/usr/local/towncompute/bin/towncompute-configure` | Creates the user, database, role and `hub.env`. |
| `/usr/local/towncompute/searxng/` | The bundled SearXNG web search server: `python/` (its own CPython), `src/`, `site/` (locked wheels) and `settings.template.yml`. |
| `/usr/local/towncompute/uninstall.sh` | Uninstall, keeping or removing data. |
| `/usr/local/towncompute/licenses/` | `LICENSE`, `NOTICE` and third-party license texts. |
| `/Library/LaunchDaemons/org.towncompute.service.plist` | The hub service job. |
| `/Library/LaunchDaemons/org.towncompute.lucid.plist` | The LUCID job. |
| `/Library/LaunchDaemons/org.towncompute.searxng.plist` | The web search job (hub mode only). |
| `/Library/LaunchDaemons/org.towncompute.postgres.plist` | The bundled PostgreSQL job (hub on the bundled database only). |
| `/usr/local/towncompute/postgres/` | The bundled PostgreSQL 17.6 (`bin`, `lib`, `share`). |
| `/Library/Application Support/TownCompute/pgdata/` | The bundled database files (kept on uninstall, removed by `--purge`). |

Runtime state lives outside the program files so an uninstall can keep it:

| Path | Contents |
| --- | --- |
| `/Library/Application Support/TownCompute/` | Data, LUCID identity, models and backups. |
| `/Library/Application Support/TownCompute/data/` | `TOWNCOMPUTE_DATA_DIR`: generated files, including a test certificate. |
| `/Library/Application Support/TownCompute/lucid/` | LUCID identity key and its `.control-token` file. |
| `/Library/Application Support/TownCompute/models/` | Models downloaded by the wizard. |
| `/Library/Application Support/TownCompute/backups/` | Default place for database backups. |
| `/Library/Application Support/TownCompute/searxng/settings.yml` | SearXNG settings, including its generated secret; hub mode only. |
| `/usr/local/etc/towncompute/hub.env` | Secrets and settings; mode 640, owner root:_towncompute. In hub mode it sets `TOWNCOMPUTE_SEARCH_URL` and `TOWNCOMPUTE_SEARXNG_PORT`. |
| `/Library/Logs/TownCompute/` | `service.log`, `lucid.log`, `searxng.log` and `postgres.log` (`log show` also works). |

All the daemons run as the hidden user `_towncompute`, created on first configure.

## PostgreSQL 17 (bundled)

The package carries PostgreSQL 17.6 (EnterpriseDB's macOS binaries, pinned by
SHA-256 in `postgres-bundle.sh`, thinned to arm64, with the pgAdmin, Stack
Builder, docs and PL/Perl, PL/Python and PL/Tcl parts removed) in
`/usr/local/towncompute/postgres`. On a hub the post-install script runs
`towncompute-configure`, which:

- creates a private cluster in `/Library/Application Support/TownCompute/pgdata`,
  owned by `_towncompute` (mode 0700), with SCRAM passwords, UTF-8 and the `C`
  locale, listening on `127.0.0.1` only, on port 5545 (the next free port from
  5546 to 5565 if another program holds it; the chosen port is saved as `PGPORT`);
- starts it with the launchd job `org.towncompute.postgres`, waits until it
  answers, then creates the `towncompute` role and database;
- writes `hub.env` with `DATABASE_URL`, `PG_SUPERUSER_PASSWORD`, `PG_APP_PASSWORD`,
  `PGPORT` and `TOWNCOMPUTE_PG_BUNDLED=1`, and starts the service after the
  database is up (at boot launchd starts them together; the service stops while
  the database is not ready and launchd restarts it a few seconds later).

A helper never runs PostgreSQL. Converting a hub to a helper stops the job and
leaves the data on disk.

**An upgrade never moves a hub's database.** If `hub.env` already names another
PostgreSQL server (for example a Homebrew server set up by an earlier version) and has no
`TOWNCOMPUTE_PG_BUNDLED=1`, the hub keeps using that server. If that server is not
answering, the package still installs its files and `towncompute-configure`
(exit code 3) says to start it, then run `sudo /usr/local/towncompute/bin/towncompute-configure`.

The binaries load their libraries through `@loader_path/../lib`, so the folder is
relocatable. `uninstall.sh` stops the database with a fast shutdown and unloads
the job; the data stays in `pgdata` until `uninstall.sh --purge`.

`TOWNCOMPUTE_PG_BIN_DIR` in `hub.env` lets the dashboard's backup feature find
`pg_dump` and `pg_restore` (the bundled ones on a bundled hub).

## Install

```sh
sudo installer -pkg TownCompute-0.1.15-arm64.pkg -target /
```

The post-install script creates the `_towncompute` user, writes
`/usr/local/etc/towncompute/hub.env` (generating the encryption key and database
password once and keeping them on later installs), loads the launchd jobs and
prints the address to open:

```
TownCompute configured. Open http://<this computer>:8090/setup
```

Do the first setup on the main computer itself (`http://localhost:8090/setup`)
or from a computer on the same local network. From the internet or over
Tailscale it is refused.

A re-configure (every update runs one) keeps the settings listed under
[Settings that updates keep](../../docs/manual/02-new-users-technical.md#settings-that-updates-keep).

The database password and encryption key are generated on the machine and never
printed. If you installed a package you built yourself, it is unsigned, and macOS may
refuse it until you allow it in **System Settings > Privacy & Security**, or
you run `xattr -d com.apple.quarantine` on the file. The release package needs
neither.

### Install as a helper

A helper adds only its AI power to a hub: it runs LUCID and its launchd job and
needs no PostgreSQL and no TownCompute service.

The easy way is in the browser. Install the package the normal way, then open
`http://localhost:8090/setup` on this computer. On the first page choose **Make
this computer a helper for an existing hub**, paste the code from the hub's
**Your computers** page, and choose **Make this computer a helper**. The page
says "This computer is now a helper. You can close this page." If it says
instead that it lost contact with this computer, open **Your computers** on the
main hub and check that the computer appears there. No terminal command is
needed.

Advanced: to choose at install time instead, the macOS installer does not
forward the caller's environment, so choose the mode with a file written just
before the install:

```sh
printf '%s\n' helper | sudo tee /var/tmp/towncompute-install-mode
sudo installer -pkg TownCompute-0.1.15-arm64.pkg -target /
```

The post-install script then runs `towncompute-configure --mode helper`, writes
`hub.env` with `TOWNCOMPUTE_MODE=helper`, loads only `org.towncompute.lucid`,
and never creates the database, role or hub job. Join a hub with
`sudo towncompute-join '<code>'`. The marker file is removed after it is read.
An existing `hub.env` keeps its mode, so an upgrade never changes the role;
the marker decides only a fresh install. An upgrade also keeps the chosen
ports and, on a computer that joined a hub, the hub addresses: `hub.env` keeps
`LUCIDD_BOOTSTRAP_PEERS`, and `towncompute-configure` puts one quoted
`--bootstrap-peer` per address back into the LUCID job. Convert an installed
hub with `towncompute-configure --mode helper` instead.

Re-run configuration at any time (it keeps existing secrets and data):

```sh
sudo /usr/local/towncompute/bin/towncompute-configure
```

## Start, stop and status

```sh
sudo launchctl print system/org.towncompute.service
sudo launchctl print system/org.towncompute.lucid
sudo launchctl kickstart -k system/org.towncompute.service
sudo launchctl bootout system/org.towncompute.service
sudo launchctl bootstrap system /Library/LaunchDaemons/org.towncompute.service.plist
```

Both jobs restart on a failed exit with a five-second throttle. LUCID listens on
127.0.0.1:11435; the service listens on `0.0.0.0:8090` by default
(another `BIND_ADDR` in `hub.env` is kept). The service retries if
PostgreSQL or LUCID is not ready yet; launchd has no cross-job ordering.

## Uninstall

```sh
sudo /usr/local/towncompute/uninstall.sh           # keeps data and configuration
sudo /usr/local/towncompute/uninstall.sh --purge   # removes everything
```

A plain uninstall unloads the jobs and deletes the program files and launchd
plists. It keeps `/Library/Application Support/TownCompute`, `hub.env`, the
`towncompute` PostgreSQL role and database, and the `_towncompute` user, so a
reinstall resumes with the same organization and secrets. `--purge` also drops
the database and role, deletes the data, configuration and logs, and removes the
user and group.

## The GitHub Actions workflow

`.github/workflows/mac-package.yml` runs by hand (`workflow_dispatch`) and on
pushes to `feat/mac-*` that touch `deploy/macos/**` or the workflow file.
Docs-only changes do not start it.

The `build` job runs `deploy/macos/build-hosted.sh <version> build/macos`, which
builds the service and the dashboard, downloads the pinned LUCID and llama.cpp
archive from `https://github.com/forkcommons/towncompute-third-party` and
verifies its SHA-256 (tag, file name and checksum are in
`deploy/third-party.lock`), then builds the `.pkg`. The job uploads it as
`towncompute-pkg`.

The `test` job first makes sure no PostgreSQL server is running on the runner,
installs the package as a hub, and runs `ci-test.sh`, which also checks that the
bundled PostgreSQL answers on 5545 (loopback only, arm64, version 17.6), that
`/health` returns 200 through it, and that uninstall and purge stop it. It writes one fact per line as `name=value` to
`macos-result.txt` and uploads it as an artifact. `ci-test.sh` checks:

- the launchd jobs are `running` and ports 8090, 11435 and the web search port
  open within five minutes, and SearXNG answers `/search?q=test&format=json`
  with 200;
- `GET /`, `GET /setup` and `GET /health` return 200;
- `POST /setup` (organization plus first admin) returns 200;
- `GET /admin/machines` returns 200 with `"reachable":true`;
- `POST /v1/chat/completions` with no model downloaded returns a plain 502/503
  service error, never a 500;
- `launchctl kickstart -k` restarts the service and the dashboard answers again;
- a plain uninstall keeps the data and `hub.env`, unloads the job and removes
  the program files;
- a reinstall starts again, keeps the same encryption key, and reports the
  organization is already set up;
- `--purge` removes the data, configuration, user, database and role.

### Pinned versions and checksums

| Part | Pin |
| --- | --- |
| third-party release | `deps-d0f55b8-llama-b13526` from `https://github.com/forkcommons/towncompute-third-party` |
| LUCID | `https://github.com/scottconverse/phase` commit `d0f55b8` |
| llama.cpp | release `b13526`, asset `llama-b13526-bin-macos-arm64.tar.gz` (Metal) |
| checksums | the archive sha256 and size are in `deploy/third-party.lock` |
| PostgreSQL | 17.6-1, `postgresql-17.6-1-osx-binaries.zip` from `get.enterprisedb.com`, sha256 `5afb85f5d764176bb00a527cfc5dd9127b9f8efaa33f5a9afbedbf6ceb985fcc` (pinned in `deploy/macos/postgres-bundle.sh`) |

## Notes

- The package this repository builds is unsigned. The signing repository above
  produces the signed, notarized copy that is published as the release file.
- `pkgbuild` uses the identifier `org.towncompute.hub`. The installed receipt is
  read with `pkgutil --pkg-info org.towncompute.hub`.
- The package installs no AI model. The setup wizard downloads one through
  LUCID, as on Windows and Linux.
- The maintainer address is a placeholder and is not exposed by the `.pkg`.

## Joining a hub and the peer port

A helper joins with one code from the hub's **Your computers** page. Paste it
on the first setup page (see "Install as a helper"). Advanced, from a terminal:

```sh
sudo /usr/local/towncompute/bin/towncompute-join 'tcjoin1....'
```

The join command saves the hub's addresses in
`/usr/local/etc/towncompute/hub.env` (`LUCIDD_BOOTSTRAP_PEERS`), adds one
`--bootstrap-peer` per address to the launchd job, and restarts
`org.towncompute.lucid`. macOS has no firewall profiles; if the `pf` packet
filter or a third-party firewall is active, allow LUCID's peer-to-peer port
(`LUCIDD_P2P_PORT` in `hub.env`, default 4002) from your local network.

## Check that web search works

On a hub, the web search job is `org.towncompute.searxng`. It binds
`127.0.0.1:18888` (or `TOWNCOMPUTE_SEARXNG_PORT` in `hub.env`) and is never
opened to the network. Check it:

```sh
sudo launchctl print system/org.towncompute.searxng
sudo grep -E '^TOWNCOMPUTE_SEARCH' /usr/local/etc/towncompute/hub.env
curl -s -o /dev/null -w '%{http_code}
' 'http://127.0.0.1:18888/search?q=test&format=json'   # 200
tail -n 50 /Library/Logs/TownCompute/searxng.log
```

Then ask the chat page a question that needs current facts; the answer lists
its sources. The service plans each search with one model line (`NO_SEARCH` or
`SEARCH:` and one or two phrases), opens up to three pages through an SSRF guard
(loopback and private addresses are refused) and logs `web search plan chosen`
lines. The technical manual's
[Web search](../../docs/manual/02-new-users-technical.md#web-search) section has
the details. Local-only mode turns web search off (no plan call, no search, no page
fetch). To run without it at all, set `TOWNCOMPUTE_SEARCH_URL=` with nothing
after it in `hub.env` and keep the line.

## Make web search lighter

Every web search first asks a model for a short plan. By default that is the
member's own model, so planning shares its queue with answers. Add
`TOWNCOMPUTE_SEARCH_PLAN_MODEL=<a small model your helpers serve, e.g. granite4.2-3b>`
to `/usr/local/etc/towncompute/hub.env` and a re-configure keeps it; unset or
empty keeps the member's model.
In a load test that sent every question through the planning step (the
search itself was simulated; a hub with helper computers), a small planner
kept 72 members answered (p95 47 s) where planning on the big model failed
about 9% of questions. The hub runs at most 30 web searches per minute in
total; a question over that limit is answered without search.
