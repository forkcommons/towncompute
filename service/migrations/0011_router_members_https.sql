-- Redesign step R1: the service owns routing, pricing and member sign-in.
--
-- Old gateway-era columns and tables are kept (append-only migrations) but are
-- no longer used. Renames here let the code stop referring to the removed
-- gateway by name.

-- Roles: staff (admin or staff), member, guest. Existing "patron" rows become
-- members; the product calls non-staff people members.
ALTER TABLE people DROP CONSTRAINT IF EXISTS people_role_check;
UPDATE people SET role = 'member' WHERE role = 'patron';
ALTER TABLE people ADD CONSTRAINT people_role_check
    CHECK (role IN ('staff', 'member', 'guest'));

-- The router records the request id itself; the old name referred to the
-- gateway that used to provide it.
ALTER TABLE usage_receipts RENAME COLUMN litellm_request_id TO request_id;
ALTER TABLE usage_receipts ADD COLUMN provider_id uuid
    REFERENCES overflow_providers(id) ON DELETE SET NULL;

-- Provider rows no longer need a gateway deployment name.
ALTER TABLE overflow_providers RENAME COLUMN litellm_model_name TO model_name;
ALTER TABLE overflow_providers DROP CONSTRAINT IF EXISTS overflow_providers_litellm_model_name_key;
ALTER TABLE overflow_providers ADD CONSTRAINT overflow_providers_model_name_key UNIQUE (model_name);
-- Optional per-provider monthly budget, in the same credits as spend_cents.
ALTER TABLE overflow_providers ADD COLUMN monthly_budget_cents bigint
    CHECK (monthly_budget_cents IS NULL OR monthly_budget_cents >= 0);

-- Where the bundled local engine listens. The router talks to its OpenAI API.
ALTER TABLE org_settings
    ADD COLUMN lucid_base_url text NOT NULL DEFAULT 'http://127.0.0.1:11435/v1';

-- Prices per provider kind and model, in credits per 1,000 tokens. A model row
-- falls back to the kind's '*' row, then the global '*' row. Local LUCID
-- defaults to zero cost while token counts are still recorded.
CREATE TABLE prices (
    id            uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    provider_kind text NOT NULL,
    model         text NOT NULL,
    input_per_1k  numeric NOT NULL DEFAULT 0 CHECK (input_per_1k >= 0),
    output_per_1k numeric NOT NULL DEFAULT 0 CHECK (output_per_1k >= 0),
    updated_at    timestamptz NOT NULL DEFAULT now(),
    UNIQUE (provider_kind, model)
);

INSERT INTO prices (provider_kind, model, input_per_1k, output_per_1k) VALUES
    ('*', '*', 0, 0),
    ('lucid', '*', 0, 0)
ON CONFLICT (provider_kind, model) DO NOTHING;

-- Member sign-in: passwords for members (staff keep staff_credentials) and
-- one-time member invites (the staff invite design, reused).
CREATE TABLE member_credentials (
    person_id     uuid PRIMARY KEY REFERENCES people(id) ON DELETE CASCADE,
    password_hash text NOT NULL,
    created_at    timestamptz NOT NULL DEFAULT now(),
    updated_at    timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE member_invites (
    id           uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    token_hash   bytea NOT NULL UNIQUE,
    email        text NOT NULL,
    display_name text,
    created_by   uuid REFERENCES people(id) ON DELETE SET NULL,
    created_at   timestamptz NOT NULL DEFAULT now(),
    expires_at   timestamptz NOT NULL,
    used_at      timestamptz
);

CREATE INDEX member_invites_email_idx ON member_invites (lower(email));

-- Routing events worth keeping for staff: a backup provider refused because
-- its budget was reached, or a provider that failed and was skipped.
CREATE TABLE router_events (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    provider_id uuid REFERENCES overflow_providers(id) ON DELETE SET NULL,
    kind        text NOT NULL,
    detail      text,
    at          timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX router_events_at_idx ON router_events (at);
