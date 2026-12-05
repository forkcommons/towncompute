-- Operator tools: updates checked from the dashboard.
--
-- The source address is a setting so a test (or a fork) can point at its own
-- release server. An empty value means the shipped default / environment
-- override is used.
ALTER TABLE org_settings
    ADD COLUMN update_check_enabled boolean NOT NULL DEFAULT true,
    ADD COLUMN updates_source_url text,
    ADD COLUMN update_last_checked_at timestamptz,
    ADD COLUMN update_last_state text,
    ADD COLUMN update_latest_version text,
    ADD COLUMN update_notes_url text,
    ADD COLUMN update_last_message text;
