-- Why the server itself turned a task or workflow off. `NULL` means the current
-- state was chosen by a user, so the console can distinguish "auto-disabled
-- after repeated failures" from a manual pause.
ALTER TABLE jobs ADD COLUMN disable_reason TEXT;
ALTER TABLE workflows ADD COLUMN disable_reason TEXT;
