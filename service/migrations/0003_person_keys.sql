-- One active LiteLLM key per person (step 5).

ALTER TABLE encrypted_keys ADD COLUMN person_id uuid REFERENCES people(id);

CREATE INDEX encrypted_keys_person_id_idx ON encrypted_keys (person_id);

-- At most one unrevoked key per person; account-issued step 3 keys keep
-- person_id NULL and are unaffected.
CREATE UNIQUE INDEX encrypted_keys_one_active_per_person
    ON encrypted_keys (person_id)
    WHERE revoked_at IS NULL;
