-- Reserve allowance while a chat is in flight (audit COR-2).
--
-- The allowance was checked before the stream and spend was only written when
-- the stream ended, so several concurrent requests all saw the same balance
-- and could spend past it. A reservation is written inside the same lock that
-- evaluates the allowance and counts as spend until the stream either settles
-- into a usage receipt or is released. Expiry is a safety net for a crash.

CREATE TABLE allowance_reservations (
    id           uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    account_id   uuid NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    amount_cents bigint NOT NULL CHECK (amount_cents >= 0),
    created_at   timestamptz NOT NULL DEFAULT now(),
    expires_at   timestamptz NOT NULL
);

CREATE INDEX allowance_reservations_account_idx
    ON allowance_reservations (account_id);

-- Every chat precheck now sums this account's receipts for the period, and the
-- top-up balance groups the same rows by period. Without an index that is a
-- full-table scan on each message.
CREATE INDEX IF NOT EXISTS usage_receipts_account_created_idx
    ON usage_receipts (account_id, created_at);

CREATE INDEX IF NOT EXISTS credit_ledger_account_idx
    ON credit_ledger (account_id);
