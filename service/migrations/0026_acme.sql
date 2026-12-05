-- Automatic HTTPS certificates (ACME, plan step 7, part A: http-01).
--
-- A hub can ask a certificate authority (Let's Encrypt) for a trusted
-- certificate for its public domain, and renew it without help. The account
-- key and the certificate's private key never live in the database; they are
-- files under the data folder's `acme/` directory (see `service/src/acme.rs`).
--
-- `tls_mode = 'acme'` joins the wizard's existing choices. `acme_challenge`
-- records which ACME challenge is in use; 'dns-01' is reserved for part B and
-- is not issued yet.
ALTER TABLE org_settings
    DROP CONSTRAINT IF EXISTS org_settings_tls_mode_check;

ALTER TABLE org_settings
    ADD CONSTRAINT org_settings_tls_mode_check
        CHECK (tls_mode IN ('cert', 'self_signed', 'none', 'acme')),
    ADD COLUMN acme_domain text,
    ADD COLUMN acme_email text,
    ADD COLUMN acme_challenge text NOT NULL DEFAULT 'http-01'
        CHECK (acme_challenge IN ('http-01', 'dns-01')),
    ADD COLUMN acme_staging boolean NOT NULL DEFAULT true,
    ADD COLUMN acme_last_attempt_at timestamptz,
    ADD COLUMN acme_last_error text,
    ADD COLUMN acme_cert_expires_at timestamptz;
