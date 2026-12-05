-- Strata: a second engine for very large mixture-of-experts models (Dec 2026).
--
-- TownCompute attaches to a Strata server the staff member already started; it
-- never installs or starts one. The server is reachable only on loopback or a
-- private LAN address, and the optional key is sealed with the same cipher as
-- backup provider keys.

ALTER TABLE org_settings
    ADD COLUMN strata_enabled boolean NOT NULL DEFAULT false,
    ADD COLUMN strata_base_url text NOT NULL DEFAULT 'http://127.0.0.1:18191',
    ADD COLUMN strata_key_ciphertext bytea,
    ADD COLUMN strata_key_nonce bytea,
    ADD COLUMN strata_key_last4 text,
    -- The thinking budget every request sends, and the room left for the
    -- visible answer after it.
    ADD COLUMN strata_reasoning_budget_tokens integer NOT NULL DEFAULT 512,
    -- No new token for this long means the engine stalled; try the next route.
    ADD COLUMN strata_stall_timeout_seconds integer NOT NULL DEFAULT 120,
    -- How many chats may wait for Strata's one free slot before falling back.
    ADD COLUMN strata_queue_limit integer NOT NULL DEFAULT 4,
    -- The model ids Strata last reported, so a request for a known big model is
    -- still routed to Strata while it is down and can fall back.
    ADD COLUMN strata_models text NOT NULL DEFAULT '[]';
