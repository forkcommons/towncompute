-- Initial TownCompute schema.

CREATE TABLE people (
    id            uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    display_name  text NOT NULL,
    email         text UNIQUE,
    role          text NOT NULL CHECK (role IN ('staff', 'patron', 'guest')),
    created_at    timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE accounts (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    person_id   uuid NOT NULL REFERENCES people(id),
    kind        text NOT NULL,
    status      text NOT NULL DEFAULT 'active',
    created_at  timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE encrypted_keys (
    id                  uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    account_id          uuid NOT NULL REFERENCES accounts(id),
    litellm_key_alias   text NOT NULL,
    ciphertext          bytea NOT NULL,
    nonce               bytea NOT NULL,
    created_at          timestamptz NOT NULL DEFAULT now(),
    revoked_at          timestamptz
);

CREATE TABLE allowance_log (
    id            uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    account_id    uuid NOT NULL REFERENCES accounts(id),
    period_start  date NOT NULL,
    amount_cents  bigint NOT NULL,
    reason        text NOT NULL,
    created_at    timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE credit_ledger (
    id           uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    account_id   uuid NOT NULL REFERENCES accounts(id),
    delta_cents  bigint NOT NULL,
    reason       text NOT NULL,
    ref          text,
    created_at   timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE guests (
    id           uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    invited_by   uuid NOT NULL REFERENCES people(id),
    code_hash    text NOT NULL UNIQUE,
    expires_at   timestamptz NOT NULL,
    redeemed_at  timestamptz
);

CREATE TABLE usage_receipts (
    id                        uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    account_id                uuid NOT NULL REFERENCES accounts(id),
    litellm_request_id        text NOT NULL UNIQUE,
    model                     text NOT NULL,
    tokens_in                 int NOT NULL DEFAULT 0,
    tokens_out                int NOT NULL DEFAULT 0,
    spend_cents               numeric NOT NULL DEFAULT 0,
    x_lucid_routed_via        text,
    x_lucid_trust_label       text,
    x_lucid_receipt_verified  text,
    x_phase_receipt           text,
    created_at                timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE daily_metrics (
    day           date PRIMARY KEY,
    requests      bigint NOT NULL DEFAULT 0,
    tokens        bigint NOT NULL DEFAULT 0,
    spend_cents   numeric NOT NULL DEFAULT 0,
    peer_routed   bigint NOT NULL DEFAULT 0
);
