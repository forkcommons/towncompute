-- Step 10: guest invite rules, tool API keys and daily energy metrics.

-- A guest invite may be redeemed into a person + account. `expires_at` means
-- the unredeemed invite expiry until redemption, then the end of the guest
-- window. `expired_at` records when the daily job closed the guest.
ALTER TABLE guests ADD COLUMN created_at timestamptz NOT NULL DEFAULT now();
ALTER TABLE guests ADD COLUMN guest_person_id uuid REFERENCES people(id);
ALTER TABLE guests ADD COLUMN account_id uuid REFERENCES accounts(id);
ALTER TABLE guests ADD COLUMN expired_at timestamptz;

CREATE TABLE guest_ledger (
    id        uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    -- Null for a blocked invite attempt, which has no guest row.
    guest_id  uuid REFERENCES guests(id) ON DELETE CASCADE,
    event     text NOT NULL CHECK (event IN ('invited', 'redeemed', 'expired', 'blocked')),
    actor     uuid REFERENCES people(id),
    at        timestamptz NOT NULL DEFAULT now(),
    detail    text
);

CREATE INDEX guest_ledger_guest_idx ON guest_ledger (guest_id, at);

-- Per-person API keys for tools (the VS Code plugin, scripts). Only the
-- SHA-256 hash is stored; the plaintext `tc_...` key is shown once.
CREATE TABLE tool_api_keys (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    person_id   uuid NOT NULL REFERENCES people(id) ON DELETE CASCADE,
    key_hash    text NOT NULL UNIQUE,
    last4       text NOT NULL,
    created_at  timestamptz NOT NULL DEFAULT now(),
    revoked_at  timestamptz
);

CREATE INDEX tool_api_keys_person_idx ON tool_api_keys (person_id);

-- Daily metrics gain token splits, an energy estimate and per-provider counts.
ALTER TABLE daily_metrics ADD COLUMN tokens_in bigint NOT NULL DEFAULT 0;
ALTER TABLE daily_metrics ADD COLUMN tokens_out bigint NOT NULL DEFAULT 0;
ALTER TABLE daily_metrics ADD COLUMN energy_wh_est numeric NOT NULL DEFAULT 0;
ALTER TABLE daily_metrics ADD COLUMN served_by jsonb NOT NULL DEFAULT '{}'::jsonb;
ALTER TABLE daily_metrics ADD COLUMN updated_at timestamptz NOT NULL DEFAULT now();

-- Published energy factors: output tokens / 1000 * factor = estimated Wh.
-- The default row is a placeholder until a reviewed published figure is used.
CREATE TABLE energy_factors (
    id                     uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    model_pattern          text NOT NULL UNIQUE,
    wh_per_1k_output_tokens numeric NOT NULL,
    source_url             text NOT NULL,
    as_of                  date NOT NULL DEFAULT CURRENT_DATE
);

INSERT INTO energy_factors (model_pattern, wh_per_1k_output_tokens, source_url, as_of)
VALUES ('*', 0.3, 'placeholder, needs review', CURRENT_DATE)
ON CONFLICT (model_pattern) DO NOTHING;
