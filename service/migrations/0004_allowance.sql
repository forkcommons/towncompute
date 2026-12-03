-- Allowance engine (plan step 6).
--
-- Town-wide settings live in a single row (the boolean primary key makes a
-- second row impossible). Every allowance decision the engine makes is written
-- to allowance_decisions so report-only mode can be reviewed before cutoff is
-- trusted.

CREATE TABLE town_settings (
    id                      boolean PRIMARY KEY DEFAULT true CHECK (id),
    monthly_allowance_cents bigint NOT NULL DEFAULT 0 CHECK (monthly_allowance_cents >= 0),
    mode                    text NOT NULL DEFAULT 'report_only'
                            CHECK (mode IN ('report_only', 'enforce')),
    reminder_at_pct         int NOT NULL DEFAULT 80
                            CHECK (reminder_at_pct BETWEEN 1 AND 100),
    grace_days              int NOT NULL DEFAULT 3 CHECK (grace_days >= 0),
    updated_at              timestamptz NOT NULL DEFAULT now()
);

INSERT INTO town_settings (id) VALUES (true) ON CONFLICT DO NOTHING;

CREATE TABLE allowance_decisions (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    account_id  uuid NOT NULL REFERENCES accounts(id),
    decided_at  timestamptz NOT NULL DEFAULT now(),
    kind        text NOT NULL CHECK (kind IN (
                    'renewed', 'topped_up', 'reminder_sent', 'grace_started',
                    'cutoff', 'allowed', 'would_block')),
    detail      jsonb NOT NULL DEFAULT '{}'::jsonb
);

CREATE INDEX allowance_decisions_account_idx
    ON allowance_decisions (account_id, decided_at);

-- One allowance grant per account per period; renewal is idempotent.
CREATE UNIQUE INDEX allowance_log_account_period
    ON allowance_log (account_id, period_start);

ALTER TABLE accounts ADD COLUMN grace_started_at timestamptz;
ALTER TABLE accounts ADD COLUMN reminder_sent_period date;
