# Developer gateway scripts

These scripts start and stop the local stack that the developer setup uses:

| Part | Address | Notes |
| --- | --- | --- |
| Postgres | `127.0.0.1:5544` | Database folder `<root>\pgdata`. |
| lucidd | `127.0.0.1:11435` | Local LUCID worker. Its peer port is 4002. It starts `llama-server` when a model is first used. |

## Files

- `start-gateway.ps1` starts each part if its port is not already listening. A
  port in use by another program, such as an installed TownCompute, counts as
  listening: choose other ports with the options below.
- `stop-gateway.ps1` stops the processes this project started, by PID file.
  `-KeepPostgres` leaves Postgres running.

## What you need

PostgreSQL, LUCID (`lucidd.exe`) and llama.cpp (`llama-server.exe`). The start
script looks on `PATH` and in the usual install folders. When a program is not
found, it stops before starting anything and says how to name it.

## Root folder

Both scripts take `-Root`, by default `%LOCALAPPDATA%\towncompute-dev`. It
holds:

- `pgdata\`: the database. Make it once with
  `initdb -D <root>\pgdata -U postgres --auth=scram-sha-256 -W`.
- `models\`: model files.
- `lucid\identity.key`: the LUCID worker identity.
- `run\` and `logs\`: PID files and logs.
- `.env`, optional. Without it, the `.env` in the repo root is read. Never commit
  either one.

## Options

| Option | What it names | Script |
| --- | --- | --- |
| `-Root` | The root folder. | both |
| `-PgData` | Another database folder. | both |
| `-PgBin` | The folder that holds `pg_ctl.exe`. | both |
| `-Lucidd` | The path of `lucidd.exe`. | start |
| `-LlamaServer` | The path of `llama-server.exe`. | start |
| `-ModelDir` | Another model folder. | start |
| `-PgPort` | Another Postgres port (default 5544). | start |
| `-LucidPort` | Another lucidd port (default 11435). | start |
| `-P2pPort` | Another lucidd peer port (default 4002). | start |
| `-KeepPostgres` | Leave Postgres running. | stop |

```powershell
.\deploy\dev\start-gateway.ps1
.\deploy\dev\stop-gateway.ps1 -KeepPostgres
```

The scripts do not start or stop the TownCompute service or the dashboard. Stop
those with Ctrl+C in their terminals.

This is a developer convenience, not an installer.
