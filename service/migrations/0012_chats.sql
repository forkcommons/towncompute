-- Redesign step R2: chat history for members, guests and staff.
--
-- A chat belongs to one person and is only readable by them. Staff cannot read
-- another person's chats in this step (there is no admin route). Chat history
-- can be switched off for the organization; when it is off nothing is stored
-- and the chat lives only in the browser tab.

CREATE TABLE chats (
    id         uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    person_id  uuid NOT NULL REFERENCES people(id) ON DELETE CASCADE,
    title      text NOT NULL DEFAULT 'New chat',
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    deleted_at timestamptz
);

CREATE INDEX chats_person_updated_idx
    ON chats (person_id, updated_at DESC) WHERE deleted_at IS NULL;

CREATE TABLE chat_messages (
    id               uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    chat_id          uuid NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
    role             text NOT NULL CHECK (role IN ('user', 'assistant')),
    content          text NOT NULL,
    created_at       timestamptz NOT NULL DEFAULT now(),
    usage_receipt_id uuid REFERENCES usage_receipts(id) ON DELETE SET NULL
);

CREATE INDEX chat_messages_chat_created_idx
    ON chat_messages (chat_id, created_at);

-- Keep chat history on by default. `chat_retention_days` null keeps chats
-- until the person deletes them.
ALTER TABLE org_settings
    ADD COLUMN keep_chat_history boolean NOT NULL DEFAULT true;
ALTER TABLE org_settings
    ADD COLUMN chat_retention_days int
        CHECK (chat_retention_days IS NULL OR chat_retention_days > 0);
