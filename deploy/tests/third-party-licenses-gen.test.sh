#!/bin/sh
# scripts/third-party-licenses.mjs writes THIRD_PARTY_LICENSES.txt for the
# installers. It must fail when a package has no licence text. Runs on Linux
# and macOS with node and git; cargo, rustc and pnpm are stand-ins here.
#
#   sh deploy/tests/third-party-licenses-gen.test.sh

set -u
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
work=$(mktemp -d "${TMPDIR:-/tmp}/tc-licgen.XXXXXX")
trap 'rm -rf "$work"' EXIT
failures=0
ok() { echo "ok - $1"; }
not_ok() { echo "not ok - $1"; failures=$((failures + 1)); }

fake=$work/repo
mkdir -p "$fake/deploy/license-texts" "$fake/dashboard" "$fake/service" "$work/bin" \
    "$work/crates/dep" "$work/npm/pkg" "$work/sysroot/share/doc/rust/licenses" "$work/lucid"
echo 'std MIT text' >"$work/sysroot/share/doc/rust/licenses/MIT.txt"
std_copyright=$work/sysroot/share/doc/rust/COPYRIGHT-library.html
echo '<p>std COPYRIGHT of the &#34;library&#34; &lt;team&gt;</p>' >"$std_copyright"
echo 'DEP LICENCE TEXT' >"$work/crates/dep/LICENSE-MIT"
echo 'NPM LICENCE TEXT' >"$work/npm/pkg/LICENSE"
echo 'lucid root licence' >"$work/lucid/LICENSE"
git -C "$work/lucid" init -q && git -C "$work/lucid" add . &&
    git -C "$work/lucid" -c user.name=t -c user.email=t@example.invalid commit -q -m pin
commit=$(git -C "$work/lucid" rev-parse HEAD)
cat >"$fake/deploy/third-party.lock" <<EOF
lucid_commit = "$(printf '%.7s' "$commit")"
lucid_source = "$work/lucid"
lucid_source_commit = "$commit"
EOF
echo '{"crates":{}}' >"$fake/deploy/license-texts/overrides.json"

cat >"$work/bin/cargo" <<EOF
#!/bin/sh
root=towncompute-service
case "\$*" in *lucid*) root=lucidd ;; esac
printf '{"workspace_members":["w"],"packages":[{"id":"w","name":"%s","version":"1.0.0","source":null,"manifest_path":"$fake/service/Cargo.toml","license":"MIT","license_file":null},{"id":"d","name":"dep","version":"2.0.0","source":"registry","manifest_path":"$work/crates/dep/Cargo.toml","license":"MIT","license_file":null,"repository":"https://example.invalid/dep"}],"resolve":{"nodes":[{"id":"w","deps":[{"pkg":"d","dep_kinds":[{"kind":null}]}]},{"id":"d","deps":[]}]}}' "\$root"
EOF
cat >"$work/bin/rustc" <<EOF
#!/bin/sh
echo "$work/sysroot"
EOF
cat >"$work/bin/pnpm" <<EOF
#!/bin/sh
printf '{"MIT":[{"name":"webpkg","versions":["3.0.0"],"paths":["$work/npm/pkg"],"homepage":"https://example.invalid/web"}]}'
EOF
chmod +x "$work/bin/cargo" "$work/bin/rustc" "$work/bin/pnpm"

gen() {
    PATH="$work/bin:$PATH" node "$root/scripts/third-party-licenses.mjs" \
        --root "$fake" --system linux-x64 --out "$work/out.txt" "$@" >"$work/log" 2>&1
}

if gen; then ok 'writes the file'; else not_ok "writes the file: $(cat "$work/log")"; fi
for want in 'DEP LICENCE TEXT' 'NPM LICENCE TEXT' 'std MIT text' 'lucid root licence' 'dep 2.0.0' 'webpkg 3.0.0'; do
    if grep -qF "$want" "$work/out.txt" 2>/dev/null; then ok "has $want"; else not_ok "has $want"; fi
done

if grep -qF 'std COPYRIGHT of the "library" <team>' "$work/out.txt" 2>/dev/null; then
    ok 'the standard library notice reads as text'
else not_ok 'the standard library notice reads as text'; fi

# The licence of a library a crate carries inside is not the crate's licence.
mkdir -p "$work/crates/dep/vendor/x"
echo 'VENDORED TEXT' >"$work/crates/dep/vendor/x/LICENSE"
if gen && grep -qF 'VENDORED TEXT' "$work/out.txt"; then ok 'adds a vendored licence'
else not_ok 'adds a vendored licence'; fi

for missing in "$work/crates/dep/LICENSE-MIT" "$work/npm/pkg/LICENSE" "$std_copyright"; do
    mv "$missing" "$work/held"
    rm -f "$work/out.txt"
    if gen; then not_ok "fails without $(basename "$missing")"
    elif [ -f "$work/out.txt" ]; then not_ok "writes nothing when a text is missing"
    else ok "fails without $(basename "$missing")"; fi
    mv "$work/held" "$missing"
done

cp "$work/bin/cargo" "$work/cargo.good"
# An empty licence file counts as missing, even with a vendored text beside it.
empty() { # label, file
    cp "$2" "$work/held" && : >"$2"
    rm -f "$work/out.txt"
    if gen; then not_ok "fails with an empty $1"
    elif [ -f "$work/out.txt" ]; then not_ok "writes nothing with an empty $1"
    else ok "fails with an empty $1"; fi
    cp "$work/held" "$2"
}
empty "licence file of a crate" "$work/crates/dep/LICENSE-MIT"
empty "licence file of a web package" "$work/npm/pkg/LICENSE"
mv "$work/crates/dep/LICENSE-MIT" "$work/terms"
: >"$work/crates/dep/TERMS"
sed -i.bak 's/"license_file":null,"repository"/"license_file":"TERMS","repository"/' "$work/bin/cargo"
rm -f "$work/out.txt"
if gen; then not_ok 'fails when the named licence file is empty'
else ok 'fails when the named licence file is empty'; fi
cp "$work/cargo.good" "$work/bin/cargo" 2>/dev/null || not_ok 'no saved cargo stand-in'
mv "$work/terms" "$work/crates/dep/LICENSE-MIT"

# Only the listed licences ship. A made-up crate with its own LICENSE file is
# still refused when that licence is not one of them.
meta_dep() { # licence, version
    sed -E -i.bak 's/("name":"dep","version":")[^"]*("[^}]*"license":)("[^"]*"|null)/\1'"$2"'\2'"$1"'/' "$work/bin/cargo"
}
cp "$work/bin/cargo" "$work/cargo.good"
refused() { # label, licence as JSON
    meta_dep "$2" 2.0.0
    rm -f "$work/out.txt"
    if gen; then not_ok "refuses $1"
    elif [ -f "$work/out.txt" ]; then not_ok "writes nothing for $1"
    elif grep -qF 'dep 2.0.0' "$work/log"; then ok "refuses $1"
    else not_ok "names the package for $1: $(cat "$work/log")"; fi
    cp "$work/cargo.good" "$work/bin/cargo"
}
accepted() {
    meta_dep "$2" 2.0.0
    if gen; then ok "accepts $1"; else not_ok "accepts $1: $(cat "$work/log")"; fi
    cp "$work/cargo.good" "$work/bin/cargo"
}
refused 'a GPL crate' '"GPL-3.0-only"'
refused 'no licence' null
refused 'MIT AND GPL' '"MIT AND GPL-3.0-only"'
refused 'GPL or LGPL in brackets' '"(GPL-2.0-only OR LGPL-3.0-only) AND MIT"'
accepted 'MIT OR GPL' '"MIT OR GPL-3.0-only"'
accepted 'the old slash form' '"MIT\/Apache-2.0"'
accepted 'an exception and brackets' '"(MIT OR Apache-2.0) AND Apache-2.0 WITH LLVM-exception"'

# Two MPL-2.0 crates were decided on, by name, version and licence.
decided() { # label, expected (yes or no), name, version, licence
    sed -E -i.bak 's/"name":"dep"/"name":"'"$3"'"/' "$work/bin/cargo"
    sed -E -i.bak 's/("name":"'"$3"'","version":")[^"]*("[^}]*"license":)"[^"]*"/\1'"$4"'\2"'"$5"'"/' "$work/bin/cargo"
    if gen; then got=yes; else got=no; fi
    if [ "$got" = "$2" ]; then ok "$1"; else not_ok "$1: $(tail -4 "$work/log")"; fi
    cp "$work/cargo.good" "$work/bin/cargo"
}
decided 'accepts attohttpc 0.30.1' yes attohttpc 0.30.1 MPL-2.0
decided 'accepts option-ext 0.2.0' yes option-ext 0.2.0 MPL-2.0
decided 'refuses a newer attohttpc' no attohttpc 0.30.2 MPL-2.0
decided 'refuses option-ext under another licence' no option-ext 0.2.0 GPL-3.0-only
decided 'refuses any other MPL-2.0 crate' no otherdep 1.0.0 MPL-2.0

# An override stands for one version and one licence of a package.
mv "$work/crates/dep/LICENSE-MIT" "$work/held"
echo 'OVERRIDE TEXT' >"$fake/deploy/license-texts/dep.txt"
echo '{"crates":{"dep 2.0.0":{"license":"MIT","file":"dep.txt"}}}' >"$fake/deploy/license-texts/overrides.json"
if gen && grep -qF 'OVERRIDE TEXT' "$work/out.txt"; then ok 'uses an override'
else not_ok "uses an override: $(cat "$work/log")"; fi
meta_dep '"MIT"' 2.1.0
rm -f "$work/out.txt"
if gen; then not_ok 'refuses an override of another version'
else ok 'refuses an override of another version'; fi
cp "$work/cargo.good" "$work/bin/cargo"
meta_dep '"Apache-2.0"' 2.0.0
if gen; then not_ok 'refuses an override of another licence'
else ok 'refuses an override of another licence'; fi
cp "$work/cargo.good" "$work/bin/cargo"
echo '{"crates":{}}' >"$fake/deploy/license-texts/overrides.json"
mv "$work/held" "$work/crates/dep/LICENSE-MIT"

# A patched copy of a crate kept beside the sources has no registry source.
sed -i.bak 's/"source":"registry",/"source":null,/' "$work/bin/cargo"
if gen && grep -qF 'DEP LICENCE TEXT' "$work/out.txt"; then ok 'has a local patched crate'
else not_ok 'has a local patched crate'; fi
cp "$work/cargo.good" "$work/bin/cargo"

# The pinned LUCID source: kept after the first fetch, or given as a folder.
sed -i.bak "s|^lucid_source = .*|lucid_source = \"$work/nowhere\"|" "$fake/deploy/third-party.lock"
if gen; then ok 'uses the kept LUCID source'; else not_ok "uses the kept LUCID source: $(cat "$work/log")"; fi
rm -rf "${fake:?}/target"
if gen; then not_ok 'fails when the source cannot be fetched'
elif grep -qF -- '--lucid-source' "$work/log"; then ok 'says what to do when the source cannot be fetched'
else not_ok "says what to do when the source cannot be fetched: $(tail -3 "$work/log")"; fi
if gen --lucid-source "$work/lucid"; then ok 'takes --lucid-source'
else not_ok "takes --lucid-source: $(cat "$work/log")"; fi
echo changed >>"$work/lucid/LICENSE"
if gen --lucid-source "$work/lucid"; then not_ok 'refuses a changed checkout'
else ok 'refuses a changed checkout'; fi

[ "$failures" -eq 0 ] || { echo "$failures test(s) failed"; exit 1; }
echo 'all licence file tests passed'
