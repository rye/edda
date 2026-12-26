-- Owner: edd-accounts. Lets a program that is still running, or that is started again,
-- use a schema that a newer one has updated.
ALTER TABLE edd_account.migration
	-- Programs from before a breaking migration refuse to start after it.
	ADD COLUMN is_breaking BOOLEAN NOT NULL DEFAULT false;
