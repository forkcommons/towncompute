-- Usage receipts are keyed by our own uuid, not the provider's request id
-- (audit COR-8). A provider that returns a constant request id made every
-- later receipt hit ON CONFLICT DO NOTHING, so only the first request was
-- charged. The provider id is still stored, for display, but is no longer
-- unique; the primary key `id` is the idempotency key.

ALTER TABLE usage_receipts
    DROP CONSTRAINT IF EXISTS usage_receipts_litellm_request_id_key;

ALTER TABLE usage_receipts
    DROP CONSTRAINT IF EXISTS usage_receipts_request_id_key;

CREATE INDEX IF NOT EXISTS usage_receipts_request_id_idx
    ON usage_receipts (request_id);
