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
        --root "$fake" --system linux-x64 --out "$work/out.txt" >"$work/log" 2>&1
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

[ "$failures" -eq 0 ] || { echo "$failures test(s) failed"; exit 1; }
echo 'all licence file tests passed'
