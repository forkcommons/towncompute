# Release public keys

This folder is the one place the Linux updater looks for the TownCompute
release public key(s). It holds the current public key, `release-2026.pem`
(an RSA 4096-bit key); with no `.pem` file here, `towncompute-apply-update`
behaves exactly as before and does not check a release signature.

`build-deb.sh` installs every `*.pem` file into
`/usr/share/towncompute/release-keys/` (root-owned, mode 0644). Once a key is
installed, every release must ship a detached signature of `SHA256SUMS.txt` as
`SHA256SUMS.txt.sig` made with `openssl dgst -sha256 -sign` (RSA PKCS#1 v1.5,
SHA-256) and checked with `openssl dgst -sha256 -verify`; a missing, truncated
or wrong signature refuses the update.

Never commit a private key here. The design is item C12 in the owner's goals
folder (`TownCompute-LINUX-SIG-20261212.md`).
