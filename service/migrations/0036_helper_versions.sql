-- The software version each helper computer last reported to the hub
-- (POST /helper/report from the helper's own update agent). Keyed by the
-- helper's LUCID peer id. The dashboard shows it next to each helper.
CREATE TABLE helper_versions (
    peer_id    text PRIMARY KEY,
    version    text NOT NULL,
    os         text NOT NULL,
    last_seen  timestamptz NOT NULL DEFAULT now()
);
