-- The owner is not always a town: a hub can be run by a town, a library, a
-- co-op or a nonprofit. Rename the single settings row and its name column to
-- organization wording. Data is kept; old migrations are unchanged.

ALTER TABLE town_settings RENAME TO org_settings;
ALTER TABLE org_settings RENAME COLUMN town_name TO org_name;
