# TownCompute on Linux (.deb)

A Debian package for Ubuntu 24.04 and Debian 12 that installs the whole hub:
the TownCompute service (dashboard and chat page), LUCID (`lucidd` plus the
llama.cpp `llama-server`), systemd units, and the configuration that uses the
distribution's PostgreSQL. No PostgreSQL binaries are bundled and no database
is created outside the distribution's cluster. `postgresql` and
`postgresql-client` are `Recommends:`, not `Depends:`: a default `apt install`
still pulls them in, while a helper installs with
`--no-install-recommends` and `TOWNCOMPUTE_INSTALL_MODE=helper` and needs no
database server.

apt may configure this package before PostgreSQL. The hub setup then waits: dpkg
calls `postinst triggered` at the end of the same install (`debian/triggers`).

`build-deb.sh` makes the package from parts that are already built.
`.github/workflows/linux-package.yml` builds those parts on an Ubuntu runner,
makes the package, and tests install, setup, stop/start, remove, reinstall and
purge on the same runner. Nothing is built on Windows.

## Build

```sh
deploy/linux/build-deb.sh \
  --service              build/towncompute-service \
  --dashboard            build/dashboard \
  --lucidd               build/lucidd \
  --llama-runtime        build/runtime-cpu \
  --llama-runtime-vulkan build/runtime-vulkan \
  --out                  build/linux
```

The inputs are:

| Argument | What it is |
| --- | --- |
| `--service` | The release `towncompute-service` binary. |
| `--dashboard` | The built dashboard directory (must contain `index.html`). |
| `--lucidd` | The release `lucidd` binary from our fork. |
| `--llama-runtime` | The CPU build: a directory holding `llama-server` and its shared libraries. Installed as `runtime-cpu/`. |
| `--llama-runtime-vulkan` | Optional Vulkan build, installed as `runtime-vulkan/`. |
| `--licenses` | Optional third-party license texts (default `deploy/windows/licenses`). |
| `--searxng-cache` | Optional cache for the pinned SearXNG and CPython archives (default `build/searxng-cache`). The build downloads them from `deploy/searxng/pins.env` and checks every SHA-256. |
| `--out` | Output directory (default `build/linux`). |
| `--version` | Optional; defaults to the version in `service/Cargo.toml`. |
| `--arch` | Optional; defaults to `amd64`. |

The output is `build/linux/towncompute_<version>_amd64.deb` and `SHA256SUMS`.

## What the package installs

| Path | Contents |
| --- | --- |
| `/opt/towncompute/service/towncompute-service` | The Rust service. |
| `/opt/towncompute/dashboard/` | The built dashboard (the service serves it). |
| `/opt/towncompute/lucid/lucidd` | LUCID. |
| `/opt/towncompute/lucid/runtime-cpu/` | The CPU `llama-server` and its shared libraries. |
| `/opt/towncompute/lucid/runtime-vulkan/` | The Vulkan `llama-server` and its shared libraries. |
| `/opt/towncompute/bin/towncompute-configure` | Creates the database, role and `hub.env`. |
| `/opt/towncompute/searxng/` | The bundled SearXNG web search server: `python/` (its own CPython), `src/`, `site/` (locked wheels) and `settings.template.yml`. |
| `/opt/towncompute/licenses/` | `LICENSE`, `NOTICE` and third-party license texts. |
| `/lib/systemd/system/towncompute.service` | The hub service unit. |
| `/lib/systemd/system/towncompute-lucid.service` | The LUCID unit. |
| `/lib/systemd/system/towncompute-searxng.service` | The web search unit (hub mode only). |

Runtime state lives outside the package so a remove can keep it:

| Path | Contents |
| --- | --- |
| `/var/lib/towncompute/` | Data, LUCID identity, models and backups. |
| `/var/lib/towncompute/data/` | `TOWNCOMPUTE_DATA_DIR`: generated files, including a test certificate. |
| `/var/lib/towncompute/lucid/` | LUCID identity key and its `.control-token` file. |
| `/var/lib/towncompute/models/` | Models downloaded by the wizard. |
| `/var/lib/towncompute/backups/` | Default place for database backups. |
| `/var/lib/towncompute/searxng/settings.yml` | SearXNG settings, including its generated secret; hub mode only. |
| `/etc/towncompute/hub.env` | Secrets and settings; mode 600, owner root:towncompute. In hub mode it sets `TOWNCOMPUTE_SEARCH_URL` and `TOWNCOMPUTE_SEARXNG_PORT`. |

Logs go to journald: `journalctl -u towncompute -u towncompute-lucid`.

## Install

```sh
sudo apt-get install -y ./towncompute_0.1.15_amd64.deb
```

The post-install script creates the system user `towncompute`, creates the
PostgreSQL role and database `towncompute` through `runuser -u postgres psql`,
writes `/etc/towncompute/hub.env` (generating the encryption key and database
password once and keeping them on later installs), enables the units (the web search
unit on a hub only) and starts them. It prints the address to open:

```
TownCompute configured. Open http://<this computer>:8090/setup
```

Do the first setup on the main computer itself (`http://localhost:8090/setup`)
or from a computer on the same local network. From the internet or over
Tailscale it is refused.

A re-configure (every update runs one) keeps the settings listed under
[Settings that updates keep](../../docs/manual/02-new-users-technical.md#settings-that-updates-keep).

The database password and encryption key are generated on the machine and never
printed. `TOWNCOMPUTE_PG_BIN_DIR` is set to the PostgreSQL bin directory found
under `/usr/lib/postgresql/*/bin`.

### Install as a helper

A helper adds only its AI power to a hub: it runs LUCID and its unit and needs
no PostgreSQL and no TownCompute service.

The easy way is in the browser. Install the package the normal way, then open
`http://localhost:8090/setup` on this computer. On the first page choose **Make
this computer a helper for an existing hub**, paste the code from the hub's
**Your computers** page, and choose **Make this computer a helper**. The page
says "This computer is now a helper. You can close this page." If it says
instead that it lost contact with this computer, open **Your computers** on the
main hub and check that the computer appears there. No terminal command is
needed.

Advanced: to choose at install time instead, skip the recommended PostgreSQL packages:

```sh
sudo TOWNCOMPUTE_INSTALL_MODE=helper apt-get install -y --no-install-recommends \
  ./towncompute_0.1.15_amd64.deb
```

The post-install script then runs `towncompute-configure --mode helper`: it
writes `hub.env` with `TOWNCOMPUTE_MODE=helper`, enables and starts only
`towncompute-lucid.service`, and never creates the database, role or hub
service. Join a hub with `sudo towncompute-join '<code>'`. An existing
`hub.env` keeps its mode, so an upgrade never changes the role; the environment
variable decides only a fresh install. Convert an installed hub with
`towncompute-configure --mode helper` instead.

Re-run configuration at any time (it keeps existing secrets and data):

```sh
sudo /opt/towncompute/bin/towncompute-configure
```

## Start, stop and status

```sh
systemctl status towncompute towncompute-lucid postgresql
sudo systemctl restart towncompute
sudo systemctl stop towncompute towncompute-lucid
sudo systemctl start towncompute-lucid towncompute
```

The units restart on failure with a five-second delay. LUCID listens on
127.0.0.1:11435; the service listens on `0.0.0.0:8090` by default
(another `BIND_ADDR` in `hub.env` is kept); on a hub, web search
(SearXNG) listens on `127.0.0.1:18888`. The service unit is
ordered after `postgresql.service` and `towncompute-lucid.service`, and requires
LUCID. PostgreSQL is a soft dependency (`Wants=`) on purpose: `postgresql.service`
is generated by the distribution's init script, so a hard `Requires=` would make
the install brittle. If the database is still starting, the service's
`Restart=on-failure` retries.

All units run as the unprivileged `towncompute` user with `NoNewPrivileges`,
`ProtectSystem=strict`, `PrivateTmp`, `ProtectHome` and writes limited to
`/var/lib/towncompute`.

## Remove and purge

```sh
sudo apt-get remove towncompute    # keeps data, configuration and database
sudo apt-get purge towncompute     # removes data, configuration, user and database
```

`remove` stops and disables the units and deletes the program files. It keeps
`/var/lib/towncompute`, `/etc/towncompute/hub.env`, the `towncompute` PostgreSQL
role and the `towncompute` database, so a reinstall resumes with the same
organization and secrets. `purge` also drops the database and role, removes the
data and configuration directories, and deletes the system user and group.

## The GitHub Actions workflow

`.github/workflows/linux-package.yml` runs by hand (`workflow_dispatch`) and on
pushes to `feat/linux-*` that touch `deploy/linux/**` or the workflow file.
Docs-only changes do not start it.

The `build` job builds the service and the dashboard, runs
`deploy/third-party-fetch.sh linux-x64` to download the pinned LUCID and
llama.cpp archive from `https://github.com/forkcommons/towncompute-third-party`
and verify its SHA-256 (tag, file name and checksum are in
`deploy/third-party.lock`), then runs `build-deb.sh` and uploads the `.deb`.

The `test` job installs PostgreSQL from the distribution, installs the package,
and runs `ci-test.sh`. It writes one fact per line as `name=value` to
`linux-result.txt` and uploads it as an artifact. `ci-test.sh` checks:

- the units are active and ports 8090, 11435 and the web search port open within
  five minutes, and SearXNG answers `/search?q=test&format=json` with 200;
- `GET /`, `GET /setup` and `GET /health` return 200;
- `POST /setup` (organization plus first admin) returns 200;
- `GET /admin/machines` returns 200 with `"reachable":true`;
- `POST /v1/chat/completions` with no model downloaded returns a plain 502/503
  service error, never a 500;
- `systemctl restart towncompute` works and the dashboard answers again;
- `apt-get remove` keeps `/var/lib/towncompute` and `hub.env`;
- a reinstall starts again, keeps the same encryption key, and reports the
  organization is already set up;
- `apt-get purge` removes the data, the configuration, the system user, the
  database and the role.

### Pinned versions and checksums

| Part | Pin |
| --- | --- |
| third-party release | `deps-d0f55b8-llama-b13526` from `https://github.com/forkcommons/towncompute-third-party` |
| LUCID | `https://github.com/scottconverse/phase` commit `d0f55b8` |
| llama.cpp | release `b13526`, assets `llama-b13526-bin-ubuntu-x64.tar.gz` (CPU) and `llama-b13526-bin-ubuntu-vulkan-x64.tar.gz` (Vulkan) |
| checksums | the archive sha256 and size are in `deploy/third-party.lock` |
| PostgreSQL | the distribution's package (16 on Ubuntu 24.04, 15 on Debian 12), a `Recommends:` entry |

The `linux-x64` archive ships both the CPU and the Vulkan llama.cpp builds
(`runtime-cpu/` and `runtime-vulkan/`). `towncompute-configure` picks one:

- Vulkan when the Vulkan loader (`libvulkan.so.1`) is installed and either
  `vulkaninfo --summary` reports a `PHYSICAL_DEVICE_TYPE_DISCRETE_GPU` or
  `PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU` device, or (without `vulkaninfo`) a
  DRM render node exists — a software Vulkan device stays on CPU;
- CPU otherwise.

The choice is logged, written to `hub.env` as `LUCIDD_LLAMA_RUNTIME_FLAVOR` and
`LUCIDD_LLAMA_SERVER_BINARY`, and used by the LUCID unit. The package depends on
`libvulkan1` and recommends `mesa-vulkan-drivers`, the Vulkan build's runtime.
The GitHub runner has no GPU, so its `linux-result.txt` records
`llama_runtime_flavor=cpu`.

## Notes

- `Maintainer:` in `build-deb.sh` is Scott Converse <sconverse@gmail.com>.
- The package installs no AI model. The setup wizard downloads one through
  LUCID, as on Windows.

## Joining a hub and the peer port

A helper joins with one code from the hub's **Your computers** page. Paste it
on the first setup page (see "Install as a helper"). Advanced, from a terminal:

```sh
sudo /opt/towncompute/bin/towncompute-join 'tcjoin1....'
```

The join command saves the hub's addresses in
`/etc/towncompute/hub.env` (`LUCIDD_BOOTSTRAP_PEERS`), writes a systemd drop-in
(`/etc/systemd/system/towncompute-lucid.service.d/bootstrap.conf`) with one
`--bootstrap-peer` per address, and restarts `towncompute-lucid`. The unit uses
`KillMode=control-group`, so stopping it also stops `llama-server` and
`ggml-rpc-server`; a child left behind would hold LUCID's listening port.

The configure script opens LUCID's peer-to-peer port with `ufw` or
`firewall-cmd` when either is active. If you use another firewall, allow that
port (`LUCIDD_P2P_PORT` in `hub.env`, default 4002) from your local network.

## Check that web search works

On a hub, the web search unit is `towncompute-searxng`. It binds
`127.0.0.1:18888` (or `TOWNCOMPUTE_SEARXNG_PORT` in `hub.env`) and is never
opened to the network. Check it:

```sh
systemctl status towncompute-searxng
sudo grep -E '^TOWNCOMPUTE_SEARCH' /etc/towncompute/hub.env
curl -s -o /dev/null -w '%{http_code}
' 'http://127.0.0.1:18888/search?q=test&format=json'   # 200
journalctl -u towncompute-searxng -n 50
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
to `/etc/towncompute/hub.env` and a re-configure keeps it; unset or empty keeps
the member's model.
In a load test that sent every question through the planning step (the
search itself was simulated; a hub with helper computers), a small planner
kept 72 members answered (p95 47 s) where planning on the big model failed
about 9% of questions. The hub runs at most 30 web searches per minute in
total; a question over that limit is answered without search.
