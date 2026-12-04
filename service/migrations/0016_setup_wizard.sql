-- Redesign step R3d: the setup wizard.
--
-- Progress lives on the single settings row: the step to resume at, whether the
-- wizard was finished, the address members type, the HTTPS choice and the
-- contact shown on the quick-start sheet.
ALTER TABLE org_settings
    ADD COLUMN setup_step int NOT NULL DEFAULT 1
        CHECK (setup_step BETWEEN 1 AND 7),
    ADD COLUMN setup_completed_at timestamptz,
    ADD COLUMN public_host text,
    ADD COLUMN public_port int
        CHECK (public_port IS NULL OR (public_port BETWEEN 1 AND 65535)),
    ADD COLUMN tls_mode text
        CHECK (tls_mode IN ('cert', 'self_signed', 'none')),
    ADD COLUMN tls_cert_path text,
    ADD COLUMN tls_key_path text,
    ADD COLUMN support_contact text;

-- An organization that already exists has finished setting up. A brand-new
-- install is marked complete here too; POST /setup clears it so the first
-- admin continues through the remaining steps.
UPDATE org_settings SET setup_completed_at = now();
