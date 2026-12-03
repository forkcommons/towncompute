-- Overflow provider list (plan step 8b).
--
-- Replaces the single co-op row with an ordered list of providers the gateway
-- may overflow to. Keys are sealed with the same AES-256-GCM cipher as person
-- keys; only the last four characters are kept in clear text.

CREATE TABLE overflow_providers (
    id                 uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    kind               text NOT NULL CHECK (kind IN
                           ('coop', 'ollama', 'openai_compatible', 'azure_openai')),
    label              text NOT NULL,
    base_url           text NOT NULL,
    model              text NOT NULL,
    api_version        text,
    enabled            boolean NOT NULL DEFAULT false,
    priority           integer NOT NULL DEFAULT 1,
    key_ciphertext     bytea,
    key_nonce          bytea,
    key_last4          text,
    litellm_model_name text NOT NULL UNIQUE,
    updated_by         uuid REFERENCES people(id),
    updated_at         timestamptz NOT NULL DEFAULT now()
);

-- Carry the step 8 co-op row (and its key, if Scott already entered one) over
-- as the first provider. Its LiteLLM name is kept so existing deployments and
-- keys continue to work.
INSERT INTO overflow_providers
    (kind, label, base_url, model, enabled, priority, key_ciphertext, key_nonce,
     key_last4, litellm_model_name, updated_by, updated_at)
SELECT 'coop', 'Inference Co-op', base_url, model, enabled, 1,
       key_ciphertext, key_nonce, key_last4, 'coop-overflow', updated_by, updated_at
FROM provider_settings
WHERE name = 'coop';

DROP TABLE provider_settings;
