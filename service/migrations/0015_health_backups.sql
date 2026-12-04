-- Redesign step R3b: System status, email alerts and nightly backups.
--
-- Every part of the service gets a plain-language state (ok, warning,
-- problem). Staff see it on the System status page; staff admins also get an
-- email when a part breaks and when it is fixed.

-- Where nightly backups go, how long they are kept, when they run, and
-- whether they run at all.
ALTER TABLE org_settings
    ADD COLUMN backup_folder text,
    ADD COLUMN backup_keep_days int NOT NULL DEFAULT 14
        CHECK (backup_keep_days >= 1),
    ADD COLUMN backup_daily_time text NOT NULL DEFAULT '02:30',
    ADD COLUMN backup_enabled boolean NOT NULL DEFAULT true;

-- The last outgoing email result, so System status can say plainly when the
-- last email did not go out. Never holds the mail password.
ALTER TABLE org_settings
    ADD COLUMN email_last_ok_at timestamptz,
    ADD COLUMN email_last_error text,
    ADD COLUMN email_last_error_at timestamptz;

-- One row per backup attempt. `file_name` is the name inside the backup
-- folder; `ok` is false until the dump finishes cleanly.
CREATE TABLE backups (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    file_name   text NOT NULL,
    size_bytes  bigint NOT NULL DEFAULT 0,
    started_at  timestamptz NOT NULL DEFAULT now(),
    finished_at timestamptz,
    ok          boolean NOT NULL DEFAULT false,
    message     text
);

CREATE INDEX backups_started_idx ON backups (started_at DESC);

-- Every change of a part's state, plus whether an email went out for it.
-- The alert task uses the latest row per part to tell a new problem from one
-- that is still there.
CREATE TABLE alert_events (
    id         uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    part       text NOT NULL,
    state      text NOT NULL CHECK (state IN ('ok', 'warning', 'problem')),
    message    text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    emailed    boolean NOT NULL DEFAULT false
);

CREATE INDEX alert_events_created_idx ON alert_events (created_at DESC);
CREATE INDEX alert_events_part_idx ON alert_events (part, created_at DESC);
