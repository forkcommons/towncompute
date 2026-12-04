# Third-party components shipped with TownCompute

TownCompute itself is AGPL-3.0-or-later; see `LICENSE` and `NOTICE`.

| Component | Version | License | Where |
|---|---|---|---|
| LUCID (`lucidd`) | fork of `scottconverse/phase`, branch `fix/registry-catalog-refresh`, commit b30b2d0; built and published by `forkcommons/towncompute-third-party` release `deps-b30b2d0-llama-b12651` | AGPL-3.0-or-later | `lucid\lucidd.exe` |
| llama.cpp runtime (`llama-server` and DLLs) | release b12651, republished from `ggml-org/llama.cpp` by `forkcommons/towncompute-third-party` | MIT | `lucid\runtime\` |
| PostgreSQL | 17.6 | PostgreSQL License | `postgres\` |
| LLVM OpenMP runtime | bundled with llama.cpp | Apache-2.0 WITH LLVM-exception | `licenses\LICENSE-LLVM-OpenMP.txt` |

The LUCID fork is AGPL-3.0-or-later, the same license as TownCompute; the full
text is in `LICENSE`. The PostgreSQL and MIT texts follow in
`POSTGRESQL.txt` and `LLAMA-CPP-MIT.txt`.
