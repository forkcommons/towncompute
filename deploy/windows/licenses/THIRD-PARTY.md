# Third-party components shipped with TownCompute

TownCompute itself is AGPL-3.0-or-later; see `LICENSE` and `NOTICE`.

| Component | Version | License | Where |
|---|---|---|---|
| LUCID (`lucidd`) | fork of `scottconverse/phase`, tag `towncompute-pin-1102be0`, commit 1102be0a52ac; built and published by `forkcommons/towncompute-third-party` release `deps-1102be0-llama-b12994` | AGPL-3.0-or-later | `lucid\lucidd.exe` |
| llama.cpp runtime (`llama-server` and DLLs) | release b12994, republished from `ggml-org/llama.cpp` by `forkcommons/towncompute-third-party`; Vulkan build in `lucid\runtime\`, CUDA build in `lucid\runtime-cuda\` | MIT | `lucid\runtime\`, `lucid\runtime-cuda\` |
| NVIDIA CUDA runtime (`cudart64_13.dll`, `cublas64_13.dll`, `cublasLt64_13.dll`) | CUDA 13.5 redistributable files from the llama.cpp `cudart-llama-bin-win-cuda-13.5-x64` asset | NVIDIA CUDA Toolkit EULA (redistributable files) | `lucid\runtime-cuda\` |
| PostgreSQL | 17.6 | PostgreSQL License | `postgres\` |
| LLVM OpenMP runtime | bundled with llama.cpp | Apache-2.0 WITH LLVM-exception | `licenses\LICENSE-LLVM-OpenMP.txt` |

The LUCID fork is AGPL-3.0-or-later, the same license as TownCompute; the full
text is in `LICENSE`. The PostgreSQL and MIT texts follow in
`POSTGRESQL.txt` and `LLAMA-CPP-MIT.txt`. The NVIDIA CUDA runtime files are not
covered by the AGPL or MIT licenses; their terms are in
`NVIDIA-CUDA-NOTICE.txt`, with the full agreement at
https://docs.nvidia.com/cuda/eula/index.html.
