# Release public keys

This folder is the one place the Linux updater looks for the TownCompute
release public key(s). It is **empty by default**: with no `.pem` file here,
`towncompute-apply-update` behaves exactly as before and does not check a
release signature.

When the release signing key exists, put its **public** key here as one PEM
file (for example `release-2026.pem`). `build-deb.sh` installs every `*.pem`
file into `/usr/share/towncompute/release-keys/` (root-owned, mode 0644).
Once a key is installed, every release must ship a detached ECDSA P-256 /
SHA-256 signature of `SHA256SUMS.txt` as `SHA256SUMS.txt.sig`; a missing,
truncated or wrong signature refuses the update.

Never commit a private key here. The design is item C12 in the owner's goals
folder (`TownCompute-LINUX-SIG-20261212.md`).
