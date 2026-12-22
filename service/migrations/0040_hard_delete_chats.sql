-- Chats deleted before this version were only marked with deleted_at. Remove
-- them and their messages for good. Usage receipts stay.
DELETE FROM chat_messages
WHERE chat_id IN (SELECT id FROM chats WHERE deleted_at IS NOT NULL);
DELETE FROM chats WHERE deleted_at IS NOT NULL;
