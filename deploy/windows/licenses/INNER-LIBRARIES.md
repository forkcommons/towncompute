# Libraries inside the bundled PostgreSQL, CPython and Python packages

`THIRD-PARTY.md` names the parts TownCompute bundles. This file names the
libraries those parts carry inside them. Their licence texts are in
`INNER-LIBRARIES-TEXTS.txt`, `LGPL-2.1.txt`, `LGPL-3.0.txt`, `GPL-3.0.txt`,
`MPL-2.0.txt` and `POSTGRESQL.txt`. TownCompute does not change any of these libraries.

## Libraries under copyleft licences, and where their source is

The source of each is available at no charge. The release page that carries the
installers also carries `TownCompute-<version>-third-party-sources.tar.gz`, with
the source of every LGPL library below and the build scripts of the two Python
packages that carry one inside. The addresses below are the upstream ones. The
dynamic libraries can be replaced by another build of the same version.

| Library | Where it is | Licence | Source |
|---|---|---|---|
| GNU libiconv 1.15 | Windows: `postgres\bin\libiconv-2.dll` | LGPL-2.1-or-later | https://ftp.gnu.org/gnu/libiconv/libiconv-1.15.tar.gz |
| GNU libiconv 1.18 | macOS: `postgres/lib/libiconv.2.dylib` | LGPL-2.1-or-later | https://ftp.gnu.org/gnu/libiconv/libiconv-1.18.tar.gz |
| GNU libiconv | All systems: linked into the `lxml` Python package (1.18 on Linux and macOS, 1.19 on Windows) | LGPL-2.1-or-later | https://ftp.gnu.org/gnu/libiconv/libiconv-1.18.tar.gz and https://ftp.gnu.org/gnu/libiconv/libiconv-1.19.tar.gz ; the package's own source and build scripts: https://pypi.org/project/lxml/6.2.1/#files |
| GNU gettext runtime (libintl) 0.19.8 | Windows: `postgres\bin\libintl-9.dll` | LGPL-2.1-or-later | https://ftp.gnu.org/gnu/gettext/gettext-0.19.8.1.tar.gz |
| GNU gettext runtime (libintl) 0.25 | macOS: `postgres/lib/libintl.8.dylib` | LGPL-2.1-or-later | https://ftp.gnu.org/gnu/gettext/gettext-0.25.tar.gz |
| GNU libidn2 2.3.7 (with its Unicode code from GNU gnulib) | Linux: linked into the `curl_cffi` Python package | LGPL-3.0-or-later (or GPL-2.0-or-later) | https://ftp.gnu.org/gnu/libidn/libidn2-2.3.7.tar.gz ; the package's build scripts: https://github.com/lexiforest/curl-impersonate and https://pypi.org/project/curl_cffi/0.17.0/#files |

LUCID's dependencies also include the Rust crates `attohttpc` 0.30.1 and
`option-ext` 0.2.0 (MPL-2.0, text in `MPL-2.0.txt`), unchanged. Their source is
in the same release archive, and at
https://static.crates.io/crates/attohttpc/attohttpc-0.30.1.crate and
https://static.crates.io/crates/option-ext/option-ext-0.2.0.crate

## PostgreSQL 17.6 (EnterpriseDB build)

The Linux package does not bundle PostgreSQL.

| Library | Windows | macOS | Licence |
|---|---|---|---|
| OpenSSL 3 (libssl, libcrypto) | yes | yes | Apache-2.0 |
| ICU | 67 | 68 | Unicode-DFS / ICU |
| libxml2 | yes | yes | MIT |
| libxslt | yes | yes | MIT |
| zlib | 1.3.1 | 1.3.1 | Zlib |
| LZ4 | yes | yes | BSD-2-Clause |
| Zstandard | yes | yes | BSD-3-Clause |
| GNU libiconv | 1.15 | 1.18 | LGPL-2.1-or-later |
| libintl (gettext) | 0.19.8 | 0.25 | LGPL-2.1-or-later |
| winpthreads | yes | no | MIT and BSD |
| MIT Kerberos, com_err, gssapi, gssrpc | no | yes | MIT |
| libedit | no | yes | BSD-3-Clause |
| libuuid | no | yes | BSD |
| plugin_debugger | yes | yes | Artistic-2.0 |
| system_stats | yes | yes | PostgreSQL |

## CPython 3.12.16 (python-build-standalone)

`PYTHON.txt` has CPython's own licence. Built in or beside it:

| Library | Windows | Linux | macOS |
|---|---|---|---|
| OpenSSL 3, bzip2, liblzma, libffi, SQLite, Tcl/Tk, zlib | yes | yes | yes |
| Tix | yes | no | no |
| itcl 4.3.9 and Thread 3.0.7 (Tcl extensions) | no | yes | yes |
| expat, mpdecimal | yes | yes | yes |
| ncurses, libedit, libuuid | no | yes | yes |
| X11, Xau, Xft, Xrender, xcb, fontconfig, FreeType (for Tk) | no | yes | no |

All are under permissive licences. CPython's `_dbm` module is left out of the
Linux package, so it carries no Berkeley DB.

## llama.cpp runtime (build b13526)

The texts are in `VENDORED-TEXTS.txt`. None is under a copyleft licence.

| Where | Code inside |
|---|---|
| `llama` programs and libraries | cpp-httplib, nlohmann JSON, Wuffs, xxHash, sha1, sha256, rotate-bits, miniaudio, subprocess.h; on Windows also LLVM OpenMP (`libomp.dll`); on Windows and macOS also BoringSSL |
| The web page inside `llama-server` | llama.cpp's own web libraries and about 135 npm packages, among them Svelte, KaTeX and DOMPurify (taken under Apache-2.0) |

The web page also carries the llama.cpp logo and fonts from
`@ggml-org/llama-brand`. The logo is under CC BY-NC 4.0, with a separate
permission from ggml-org to pass it on, in commercial use too, as part of
software that refers to llama.cpp. The fonts are under the SIL Open Font
License. The source is https://github.com/ggml-org/llama-brand.

## Python packages (`searxng/site`)

Each package's own licence is in its `*.dist-info` folder. Some also carry
libraries compiled in:

| Package | Libraries inside | Licences |
|---|---|---|
| lxml | libxml2, libxslt, libexslt, zlib, GNU libiconv | MIT, Zlib, LGPL-2.1-or-later |
| curl_cffi | curl-impersonate, libcurl, BoringSSL, Brotli, Zstandard, zlib, c-ares, nghttp2, nghttp3, ngtcp2; on Linux also GNU libidn2 | MIT, curl, OpenSSL/ISC, BSD, Zlib; libidn2 LGPL-3.0-or-later |
| pydantic_core 2.50.5 | 80 or so Rust crates, listed with their texts in `VENDORED-TEXTS.txt` | MIT, Apache-2.0, Unicode, Zlib, BSD |
| PyYAML | libyaml | MIT |
| cffi | libffi | MIT |
