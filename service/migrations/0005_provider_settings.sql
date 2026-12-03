-- Overflow provider settings (plan step 8).
--
-- One row per external provider the gateway may overflow to. The co-op key is
-- sealed with the same AES-256-GCM cipher as person keys; only the last four
-- characters are kept in clear text so the dashboard can say a key is set.

CREATE TABLE provider_settings (
    name           text PRIMARY KEY,
    base_url       text NOT NULL DEFAULT '',
    model          text NOT NULL DEFAULT '',
    enabled        boolean NOT NULL DEFAULT false,
    key_ciphertext bytea,
    key_nonce      bytea,
    key_last4      text,
    updated_by     uuid REFERENCES people(id),
    updated_at     timestamptz NOT NULL DEFAULT now()
);

INSERT INTO provider_settings (name, base_url, model)
VALUES ('coop', 'https://gateway.inference.coop/v1', 'deepseek-flash-green')
ON CONFLICT DO NOTHING;

-- Which provider answered a request: 'lucid' (the normal path) or 'coop' (the
-- overflow fallback). Null for rows written before this migration.
ALTER TABLE usage_receipts ADD COLUMN served_by text;
