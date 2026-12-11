-- Route verification facts LUCID v0.3.1 reports on each answer.
--
-- All nullable: a LUCID older than v0.3.1 sends none of these and the column
-- stays NULL. The service caps `x_lucid_route_explanation` at 500 characters
-- before it is stored.
ALTER TABLE usage_receipts
    ADD COLUMN x_lucid_route text,
    ADD COLUMN x_lucid_verification text,
    ADD COLUMN x_lucid_route_explanation text;
