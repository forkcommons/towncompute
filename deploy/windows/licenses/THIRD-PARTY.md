# Third-party components shipped with TownCompute

TownCompute itself is AGPL-3.0-or-later; see `LICENSE` and `NOTICE`.

| Component | Version | License | Where |
|---|---|---|---|
| LUCID (`lucidd`) | fork of `scottconverse/phase`, branch `towncompute/reconcile-v0.3.1` (on upstream v0.3.1), commit 76a2d48718bd; built and published by `forkcommons/towncompute-third-party` release `deps-76a2d48-llama-b12994-2` | AGPL-3.0-or-later | `lucid\lucidd.exe` |
| llama.cpp runtime (`llama-server` and DLLs) | release b12994, republished from `ggml-org/llama.cpp` by `forkcommons/towncompute-third-party`; Vulkan build in `lucid\runtime\`, CUDA build in `lucid\runtime-cuda\` | MIT | `lucid\runtime\`, `lucid\runtime-cuda\` |
| NVIDIA CUDA runtime (`cudart64_13.dll`, `cublas64_13.dll`, `cublasLt64_13.dll`) | CUDA 13.5 redistributable files from the llama.cpp `cudart-llama-bin-win-cuda-13.5-x64` asset | NVIDIA CUDA Toolkit EULA (redistributable files) | `lucid\runtime-cuda\` |
| PostgreSQL | 17.6 | PostgreSQL License | `postgres\` |
| LLVM OpenMP runtime | bundled with llama.cpp | Apache-2.0 WITH LLVM-exception | `licenses\LICENSE-LLVM-OpenMP.txt` |
| SearXNG | commit 41017942909eb759cf3f0ed820d7b8001582ef0a (version 2026.12.6+4101794), https://github.com/searxng/searxng/commit/41017942909eb759cf3f0ed820d7b8001582ef0a | AGPL-3.0-or-later | `searxng/src/` in the Windows installer, the Linux `.deb` and the macOS `.pkg`; full text in `SEARXNG.txt`. On Windows we change `searx/valkeydb.py` with the patch file `deploy/searxng/valkeydb-pwd.patch` (Windows has no `pwd` module) and apply it during the build. |
| CPython (python-build-standalone) | 3.12.16, release 20261208 | PSF-2.0 | `searxng/python/` in the Windows installer, the Linux `.deb` and the macOS `.pkg`; full text in `PYTHON.txt` |

The LUCID fork is AGPL-3.0-or-later, the same license as TownCompute; the full
text is in `LICENSE`. The PostgreSQL and MIT texts follow in
`POSTGRESQL.txt` and `LLAMA-CPP-MIT.txt`. The NVIDIA CUDA runtime files are not
covered by the AGPL or MIT licenses; their terms are in
`NVIDIA-CUDA-NOTICE.txt`, with the full agreement at
https://docs.nvidia.com/cuda/eula/index.html.

## Python packages bundled for SearXNG

`searxng/site/` holds the wheels from `deploy/searxng/requirements-windows-x64.lock`,
`deploy/searxng/requirements-linux-x86_64.lock` or
`deploy/searxng/requirements-macos-arm64.lock`, installed with
`--require-hashes` into the bundled Python. The same packages ship on every
platform.

| Package | Version | License |
|---|---|---|
| annotated_doc | 0.0.7 | MIT |
| annotated_types | 0.8.0 | MIT |
| babel | 2.19.0 | BSD-3-Clause |
| blinker | 1.9.0 | MIT |
| certifi | 2026.11.20 | MPL-2.0 |
| cffi | 2.1.1 | MIT-0 |
| click | 8.5.1 | BSD-3-Clause |
| colorama | 0.4.6 | BSD-3-Clause |
| curl_cffi | 0.17.0 | MIT |
| flask | 3.1.3 | BSD-3-Clause |
| flask_babel | 4.0.0 | BSD-3-Clause |
| isodate | 0.7.2 | BSD-3-Clause |
| itsdangerous | 2.2.0 | BSD-3-Clause |
| jinja2 | 3.1.6 | BSD-3-Clause |
| lxml | 6.2.1 | BSD-3-Clause |
| markdown_it_py | 4.3.0 | MIT |
| markupsafe | 3.0.4 | BSD-3-Clause |
| mdurl | 0.1.2 | MIT |
| msgspec | 0.23.0 | BSD-3-Clause |
| pycparser | 3.12 | BSD-3-Clause |
| pydantic | 2.14.4 | MIT |
| pydantic_core | 2.50.5 | MIT |
| pygments | 2.21.0 | BSD-2-Clause |
| python_dateutil | 3.0.0 | Apache-2.0 OR BSD-3-Clause |
| pytz | 2026.6 | MIT |
| pyyaml | 6.0.4 | MIT |
| rich | 15.0.0 | MIT |
| shellingham | 1.5.4 | ISC |
| six | 1.17.0 | MIT |
| typer | 0.29.1 | MIT |
| typing_extensions | 4.16.0 | PSF-2.0 |
| typing_inspection | 0.4.5 | MIT |
| tzdata | 2026.6 | Apache-2.0 |
| valkey | 6.1.1 | MIT |
| werkzeug | 3.1.9 | BSD-3-Clause |
| whitenoise | 6.12.0 | MIT |
