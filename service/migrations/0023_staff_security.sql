-- Staff security: two-step sign-in, lockout after bad passwords, staff audit log.
--
-- Secrets for two-step sign-in are sealed with the same AES-256-GCM key as
-- provider keys. Recovery codes and login challenge tokens are stored as
-- SHA-256 hashes only. Failure counters are rows so they survive a restart.

ALTER TABLE org_settings
    ADD COLUMN require_two_step boolean NOT NULL DEFAULT false;

-- A row exists while a staff member is setting up or has turned on two-step
-- sign-in. `confirmed_at` is null until the first code is checked, so a
-- half-finished setup never blocks a sign-in.
CREATE TABLE staff_two_step (
    person_id           uuid PRIMARY KEY REFERENCES people(id) ON DELETE CASCADE,
    secret_ciphertext   bytea,
    secret_nonce        bytea,
    confirmed_at        timestamptz,
    -- The last accepted time step, so the same 6-digit code cannot be replayed
    -- inside its 30-second window.
    last_used_step      bigint,
    created_at          timestamptz NOT NULL DEFAULT now(),
    updated_at          timestamptz NOT NULL DEFAULT now()
);

-- One-time recovery codes. Only the hash is stored; `used_at` marks a code
-- spent, and a spent code can never be used again.
CREATE TABLE staff_recovery_codes (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    person_id   uuid NOT NULL REFERENCES people(id) ON DELETE CASCADE,
    code_hash   bytea NOT NULL,
    used_at     timestamptz,
    created_at  timestamptz NOT NULL DEFAULT now(),
    UNIQUE (person_id, code_hash)
);

CREATE INDEX staff_recovery_codes_person_idx ON staff_recovery_codes (person_id);

-- Short-lived proof that the password step succeeded. A session is only
-- created after the second step, so this row never carries a live session.
CREATE TABLE login_challenges (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    person_id   uuid NOT NULL REFERENCES people(id) ON DELETE CASCADE,
    token_hash  bytea NOT NULL UNIQUE,
    expires_at  timestamptz NOT NULL,
    used_at     timestamptz,
    created_at  timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX login_challenges_person_idx ON login_challenges (person_id);

-- Wrong-password counters. `scope` is 'account' (key is the lowercased email,
-- so unknown emails are counted too and cannot be told apart) or 'ip'.
CREATE TABLE login_failures (
    id          bigserial PRIMARY KEY,
    scope       text NOT NULL CHECK (scope IN ('account', 'ip')),
    key         text NOT NULL,
    created_at  timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX login_failures_lookup_idx ON login_failures (scope, key, created_at DESC);

-- An account or address that is locked out until a moment in time. Expired
-- rows have no effect; the nightly cleanup removes them.
CREATE TABLE login_lockouts (
    scope       text NOT NULL CHECK (scope IN ('account', 'ip')),
    key         text NOT NULL,
    until       timestamptz NOT NULL,
    created_at  timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (scope, key)
);

-- Staff activity. Rows are written only by the service and are never edited or
-- deleted through the app; a nightly job drops rows older than one year.
CREATE TABLE staff_audit_log (
    id          bigserial PRIMARY KEY,
    actor_id    uuid REFERENCES people(id) ON DELETE SET NULL,
    actor_name  text NOT NULL,
    action      text NOT NULL,
    target_id   uuid,
    target_name text,
    detail      jsonb NOT NULL DEFAULT '{}'::jsonb,
    created_at  timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX staff_audit_log_created_idx ON staff_audit_log (created_at DESC);
CREATE INDEX staff_audit_log_actor_idx ON staff_audit_log (actor_id, created_at DESC);
CREATE INDEX staff_audit_log_action_idx ON staff_audit_log (action, created_at DESC);
