-- A member invite accepted for an existing person resets their password and
-- deletes their saved chats. Record that in the records log too.
ALTER TABLE records_log DROP CONSTRAINT IF EXISTS records_log_action_check;
ALTER TABLE records_log ADD CONSTRAINT records_log_action_check
    CHECK (action IN ('retention_delete', 'export', 'delete_on_request', 'invite_reset'));
