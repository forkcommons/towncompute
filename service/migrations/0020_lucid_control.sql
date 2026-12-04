-- Full LUCID control from "Your machines".
--
-- Every change forwarded to the AI engine is written here: who did it, which
-- action, when, and whether LUCID accepted it. This is the beginning of the
-- audit log the records work will build on.
CREATE TABLE lucid_actions (
    id          bigserial PRIMARY KEY,
    person_id   uuid REFERENCES people(id) ON DELETE SET NULL,
    -- The name as it was when the action ran, so a later rename or removal
    -- does not erase who did it.
    person_name text,
    action      text NOT NULL,
    -- The model, folder or peer the action was about, when there is one.
    detail      text,
    outcome     text NOT NULL CHECK (outcome IN ('ok', 'refused', 'failed')),
    message     text,
    created_at  timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX lucid_actions_created_idx ON lucid_actions (created_at DESC);
CREATE INDEX lucid_actions_action_created_idx ON lucid_actions (action, created_at DESC);

-- LUCID has no names for the computers it finds on the network, only peer ids.
-- Staff can give each one a plain name here so the page reads like a room.
CREATE TABLE lucid_peer_names (
    peer_id    text PRIMARY KEY,
    nickname   text NOT NULL CHECK (length(trim(nickname)) > 0),
    updated_at timestamptz NOT NULL DEFAULT now()
);
