-- Allowance reminder emails go out in the member's language when it is known.
-- Null means "not known yet"; the service then writes to them in English.
ALTER TABLE people ADD COLUMN language text CHECK (language IN ('en', 'es'));
