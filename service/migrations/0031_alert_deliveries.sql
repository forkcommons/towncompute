-- Per-recipient alert delivery (audit COR-13).
--
-- One admin's failed alert email used to hide behind another admin's success,
-- and the event was only tried again after six hours. Each recipient now has
-- its own row, so only the ones that failed are retried, soon after they fail.

CREATE TABLE alert_deliveries (
    alert_event_id  uuid NOT NULL REFERENCES alert_events(id) ON DELETE CASCADE,
    address         text NOT NULL,
    attempts        int NOT NULL DEFAULT 0,
    sent_at         timestamptz,
    last_attempt_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (alert_event_id, address)
);

CREATE INDEX alert_deliveries_pending_idx
    ON alert_deliveries (last_attempt_at) WHERE sent_at IS NULL;
