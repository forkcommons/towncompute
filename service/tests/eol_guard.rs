//! Guards LF line endings in migrations (brief tc-eol).
//!
//! sqlx checksums migration files exactly as they sit on disk. A Windows
//! checkout with `core.autocrlf=true` used to rewrite them to CRLF, which
//! changed the checksum and made the service refuse to start with
//! `VersionMismatch`. `.gitattributes` pins `eol=lf`; this test proves the
//! working tree actually has LF-only migrations.
//!
//! No database needed. Not ignored: plain `cargo test` runs it.

use std::path::Path;

#[test]
fn migrations_have_no_carriage_returns() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
    let mut checked = 0;

    for entry in std::fs::read_dir(&dir).expect("read service/migrations") {
        let path = entry.expect("migration dir entry").path();
        if path.extension().and_then(|e| e.to_str()) != Some("sql") {
            continue;
        }

        let bytes = std::fs::read(&path).expect("read migration");
        let cr_count = bytes.iter().filter(|&&b| b == b'\r').count();
        assert_eq!(
            cr_count,
            0,
            "{} contains {} CR byte(s); migrations must be LF-only so sqlx \
             checksums match on every OS. Check .gitattributes and re-normalize.",
            path.display(),
            cr_count
        );
        checked += 1;
    }

    assert!(checked > 0, "no .sql files found in {}", dir.display());
}
