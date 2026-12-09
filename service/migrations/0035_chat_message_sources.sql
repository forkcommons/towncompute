-- Web sources shown under an answer when a member turned on "Search the web"
-- for that message.
--
-- A JSON array of `{"n","title","url","snippet"}` for the answer that used a
-- web search; NULL for every other message. The search block itself is never
-- stored in the prompt, only the sources the page displays.
ALTER TABLE chat_messages
    ADD COLUMN sources jsonb;
