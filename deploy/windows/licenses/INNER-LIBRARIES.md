# Libraries inside the bundled PostgreSQL, CPython and Python packages

`THIRD-PARTY.md` names the parts TownCompute bundles. This file names the
libraries those parts carry inside them. Their licence texts are in
`INNER-LIBRARIES-TEXTS.txt`, `LGPL-2.1.txt`, `LGPL-3.0.txt`, `GPL-3.0.txt`
and `POSTGRESQL.txt`. TownCompute does not change any of these libraries.

## Libraries under copyleft licences, and where their source is

The source of each is available at no charge from the address given. The
dynamic libraries can be replaced by another build of the same version.

| Library | Where it is | Licence | Source |
|---|---|---|---|
| Berkeley DB 6.0.19 | Linux: inside CPython's `_dbm` module | Berkeley DB licence (Oracle), text under "CPython build library: bdb" | https://download.oracle.com/berkeley-db/db-6.0.19.tar.gz |
| GNU libiconv 1.15 | Windows: `postgres\bin\libiconv-2.dll` | LGPL-2.1-or-later | https://ftp.gnu.org/gnu/libiconv/libiconv-1.15.tar.gz |
| GNU libiconv 1.18 | macOS: `postgres/lib/libiconv.2.dylib` | LGPL-2.1-or-later | https://ftp.gnu.org/gnu/libiconv/libiconv-1.18.tar.gz |
| GNU libiconv | All systems: linked into the `lxml` Python package (1.18 on Linux and macOS) | LGPL-2.1-or-later | https://ftp.gnu.org/gnu/libiconv/ ; the package's own source and build scripts: https://pypi.org/project/lxml/6.2.1/#files |
| GNU gettext runtime (libintl) 0.19.8 | Windows: `postgres\bin\libintl-9.dll` | LGPL-2.1-or-later | https://ftp.gnu.org/gnu/gettext/gettext-0.19.8.1.tar.gz |
| GNU gettext runtime (libintl) 0.25 | macOS: `postgres/lib/libintl.8.dylib` | LGPL-2.1-or-later | https://ftp.gnu.org/gnu/gettext/gettext-0.25.tar.gz |
| GNU libidn2 2.3.7 (with its Unicode code from GNU gnulib) | Linux: linked into the `curl_cffi` Python package | LGPL-3.0-or-later (or GPL-2.0-or-later) | https://ftp.gnu.org/gnu/libidn/libidn2-2.3.7.tar.gz ; the package's build scripts: https://github.com/lexiforest/curl-impersonate and https://pypi.org/project/curl_cffi/0.17.0/#files |

LUCID also uses `attohttpc` and `option-ext` (MPL-2.0); their
source is on https://crates.io at the versions listed in
`THIRD_PARTY_LICENSES.txt`.

## PostgreSQL 17.6 (EnterpriseDB build)

The Linux package does not bundle PostgreSQL.

| Library | Windows | macOS | Licence |
|---|---|---|---|
| OpenSSL 3 (libssl, libcrypto) | yes | yes | Apache-2.0 |
| ICU | 67 | 68 | Unicode-DFS / ICU |
| libcurl | 8.15.0 | no | curl |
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
| wxWidgets 3.2 (used by `stackbuilder.exe`) | yes | no | wxWindows Library Licence 3.1 |
| plugin_debugger | yes | yes | Artistic-2.0 |
| system_stats | yes | yes | PostgreSQL |

## CPython 3.12.16 (python-build-standalone)

`PYTHON.txt` has CPython's own licence. Built in or beside it:

| Library | Windows | Linux | macOS |
|---|---|---|---|
| OpenSSL 3, bzip2, liblzma, libffi, SQLite, Tcl/Tk, zlib | yes | yes | yes |
| Tix | yes | no | no |
| expat, mpdecimal | yes | yes | yes |
| ncurses, libedit, libuuid | no | yes | yes |
| Berkeley DB | no | yes | no |
| X11, Xau, Xft, Xrender, xcb, fontconfig, FreeType (for Tk) | no | yes | no |

All are under permissive licences except Berkeley DB (above).

## Python packages (`searxng/site`)

Each package's own licence is in its `*.dist-info` folder. Some also carry
libraries compiled in:

| Package | Libraries inside | Licences |
|---|---|---|
| lxml | libxml2, libxslt, libexslt, zlib, GNU libiconv | MIT, Zlib, LGPL-2.1-or-later |
| curl_cffi | curl-impersonate, libcurl, BoringSSL, Brotli, Zstandard, zlib, c-ares, nghttp2, nghttp3, ngtcp2; on Linux also GNU libidn2 | MIT, curl, OpenSSL/ISC, BSD, Zlib; libidn2 LGPL-3.0-or-later |
| PyYAML | libyaml | MIT |
| cffi | libffi | MIT |
