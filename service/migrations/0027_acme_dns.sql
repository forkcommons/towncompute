-- Automatic HTTPS, part B: the dns-01 challenge with a DNS provider.
--
-- A hub on a private network has no open port for http-01, so it proves domain
-- control with a TXT record at `_acme-challenge.<domain>` instead. The API
-- token for the DNS provider (Hostinger) is sealed with the same key as the
-- other provider secrets and is never returned by the API.
--
-- dns-01 is now the default for new Automatic settings; existing rows keep the
-- challenge they already recorded.
ALTER TABLE org_settings
    ADD COLUMN acme_dns_provider text
        CHECK (acme_dns_provider IS NULL OR acme_dns_provider IN ('hostinger')),
    ADD COLUMN acme_dns_zone text,
    ADD COLUMN acme_dns_token_ciphertext bytea,
    ADD COLUMN acme_dns_token_nonce bytea;

ALTER TABLE org_settings
    ALTER COLUMN acme_challenge SET DEFAULT 'dns-01';
