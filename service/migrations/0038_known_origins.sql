-- Dashboard origins seen on staff-authenticated requests. A password reset
-- email uses only an origin from this table, never one supplied by an
-- unauthenticated caller.
CREATE TABLE known_origins (
    origin       text PRIMARY KEY,
    last_seen_at timestamptz NOT NULL DEFAULT now()
);
