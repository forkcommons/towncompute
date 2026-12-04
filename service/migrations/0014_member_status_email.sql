-- Redesign step R3c: pause, restore and remove members; outgoing email.
--
-- A person is active by default. Pausing keeps every record and refuses new
-- requests; removing is a soft delete: sessions and tool keys go, usage rows,
-- receipts and chats stay for a later records decision.
ALTER TABLE people ADD COLUMN status text NOT NULL DEFAULT 'active'
    CHECK (status IN ('active', 'suspended', 'removed'));

CREATE INDEX people_status_idx ON people (status);

-- One-time password reset links, valid for one hour. Only the hash is stored.
CREATE TABLE password_resets (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    person_id   uuid NOT NULL REFERENCES people(id) ON DELETE CASCADE,
    token_hash  bytea NOT NULL UNIQUE,
    created_at  timestamptz NOT NULL DEFAULT now(),
    expires_at  timestamptz NOT NULL,
    used_at     timestamptz
);

CREATE INDEX password_resets_person_idx ON password_resets (person_id);

-- Outgoing email (SMTP). The password is sealed with the same AES-256-GCM
-- cipher as provider keys and is never returned by a route.
ALTER TABLE org_settings
    ADD COLUMN smtp_host text,
    ADD COLUMN smtp_port int,
    ADD COLUMN smtp_security text
        CHECK (smtp_security IN ('starttls', 'tls', 'none')),
    ADD COLUMN smtp_username text,
    ADD COLUMN smtp_password_ciphertext bytea,
    ADD COLUMN smtp_password_nonce bytea,
    ADD COLUMN smtp_from_address text,
    ADD COLUMN smtp_from_name text;
