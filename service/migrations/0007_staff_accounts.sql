-- Staff accounts: first-run setup, staff roles and one-time invites.

-- `role` stays the coarse person kind ('staff' vs 'patron'); `staff_role` says
-- what a staff member may do. Existing staff become admins so nobody is locked
-- out by the upgrade.
ALTER TABLE people ADD COLUMN staff_role text
    CHECK (staff_role IN ('admin', 'staff'));

UPDATE people SET staff_role = 'admin' WHERE role = 'staff';

ALTER TABLE town_settings ADD COLUMN town_name text NOT NULL DEFAULT 'TownCompute';

CREATE TABLE staff_invites (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    token_hash  bytea NOT NULL UNIQUE,
    email       text NOT NULL,
    role        text NOT NULL CHECK (role IN ('admin', 'staff')),
    created_by  uuid REFERENCES people(id) ON DELETE SET NULL,
    created_at  timestamptz NOT NULL DEFAULT now(),
    expires_at  timestamptz NOT NULL,
    used_at     timestamptz
);

CREATE INDEX staff_invites_email_idx ON staff_invites (lower(email));
