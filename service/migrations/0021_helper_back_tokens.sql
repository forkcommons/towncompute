-- Back tokens for join codes.
--
-- A hub's join code carries a random token the helper presents when it asks
-- the hub to enroll back, so trust works both ways. Only the SHA-256 hash is
-- kept, with the same expiry as the LUCID invitation, and each token works
-- once.
CREATE TABLE helper_back_tokens (
    token_hash text PRIMARY KEY,
    expires_at timestamptz NOT NULL,
    used_at    timestamptz
);

CREATE INDEX helper_back_tokens_expires_idx ON helper_back_tokens (expires_at);
