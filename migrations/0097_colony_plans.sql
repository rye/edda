-- Owner: edd-accounts. Plans for colonies, each for its account alone.
CREATE TABLE edd_account.colony_plan (
	account_id UUID NOT NULL REFERENCES edd_account.account ON DELETE CASCADE,
	-- The page makes it up. Two accounts can have the same one, and each has its own plan then.
	plan_id TEXT NOT NULL,
	-- Another one after each change. None ever comes back, so a change can name what it is based on.
	revision UUID NOT NULL,
	-- The API checks it against docs/COLONY-PLANNER.md. There are no checks here, because
	-- PostgreSQL would write the whole plan to its log if one refused it.
	content JSONB NOT NULL,
	PRIMARY KEY (account_id, plan_id)
);
