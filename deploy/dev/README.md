# Developer gateway scripts

These scripts start and stop the local stack that the developer setup uses:

| Part | Address | Notes |
| --- | --- | --- |
| Postgres | `127.0.0.1:5544` | Data dir defaults to `C:\dev\towncompute-pg\data`. |
| lucidd | `127.0.0.1:11435` | Local LUCID worker, `phi4-mini:latest`. |

## Files

- `start-gateway.ps1` — starts each part if its port is not already listening.
  Idempotent.
- `stop-gateway.ps1` — stops the processes this project started, by PID file.
  `-KeepPostgres` leaves Postgres running.

## Root directory

Both scripts take `-Root`, defaulting to `C:\dev\towncompute-gateway` (the
beside-the-repo copy the first developer setup used). A root directory holds:

- `.env` — `DATABASE_URL`, `LUCID_API_KEY` and the
  Postgres passwords. Never commit it.
- `lucid\identity.key` — LUCID worker identity.
- `run\` — PID files written by the start script.

Example:

```powershell
.\deploy\dev\start-gateway.ps1 -Root C:\dev\towncompute-gateway
.\deploy\dev\stop-gateway.ps1 -Root C:\dev\towncompute-gateway -KeepPostgres
```

The stack is a developer convenience, not an installer. Paths to the Postgres
binaries, lucidd and llama-server stay absolute inside the scripts;
adjust them if your machine differs.
