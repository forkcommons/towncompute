-- Redesign step R3a: the AI model members use.
--
-- Staff admins pick a model from the ones LUCID lists as on this computer.
-- When unset, the router keeps using TOWNCOMPUTE_DEFAULT_MODEL.

ALTER TABLE org_settings
    ADD COLUMN member_model text;
