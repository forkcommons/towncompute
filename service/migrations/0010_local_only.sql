-- Local-only mode (plan step 11).
--
-- When on, the service marks every request X-Lucid-Local-Only, never adds
-- backup providers, refuses non-LUCID models, and removes the backup models
-- it owns from the gateway. `TOWNCOMPUTE_LOCAL_ONLY=1` forces it on and makes
-- the setting read-only in the dashboard.

ALTER TABLE org_settings
    ADD COLUMN local_only boolean NOT NULL DEFAULT false;
