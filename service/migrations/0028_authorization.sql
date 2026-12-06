-- Authorization and abuse-control fixes from the main audit.
--
-- attempt counter per two-step challenge (SEC-1), a flag that says a setup is
-- replacing an already-enabled second factor (SEC-9), and a small table of
-- request timestamps used to throttle public endpoints (SEC-8, SEC-12).

ALTER TABLE login_challenges
    ADD COLUMN attempts integer NOT NULL DEFAULT 0;

ALTER TABLE staff_two_step
    ADD COLUMN re_enroll boolean NOT NULL DEFAULT false;

CREATE TABLE request_throttles (
    id          bigserial PRIMARY KEY,
    scope       text NOT NULL,
    key         text NOT NULL,
    created_at  timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX request_throttles_lookup_idx
    ON request_throttles (scope, key, created_at DESC);
