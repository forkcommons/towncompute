-- Going back to the previous version after a dashboard update.
--
-- Before an update installs, the service keeps the previous version's
-- installer (already verified when it was downloaded) and takes a database
-- backup. These four columns record what to put back, so the dashboard can
-- offer "Go back to version X" after the update.
--
-- previous_installer is the full path of the older verified installer in
-- <data dir>/updates; its SHA-256 is kept so a replaced file is refused.
-- pre_update_backup_id is the backup row taken right before the update.
ALTER TABLE org_settings
    ADD COLUMN previous_version text,
    ADD COLUMN previous_installer text,
    ADD COLUMN previous_installer_sha256 text,
    ADD COLUMN pre_update_backup_id uuid;
