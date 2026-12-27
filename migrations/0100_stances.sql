-- Owner: edd-accounts. Whom a commander supports or opposes, each for its account alone.
CREATE TABLE edd_account.stance (
	account_id UUID NOT NULL REFERENCES edd_account.account ON DELETE CASCADE,
	-- The API's ID of the commander. Every account sees every commander, and has its own list for each.
	commander TEXT NOT NULL CHECK (commander ~ '^[A-Za-z0-9._:-]{1,128}$'),
	kind TEXT NOT NULL CHECK (kind IN ('power', 'faction', 'superpower')),
	-- The game's name of a minor faction, or else the name that the searches take, such as 'edmund_mahon'.
	name TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 128),
	-- 'neither' is an answer too: nobody is to suggest that name again.
	stance TEXT NOT NULL CHECK (stance IN ('support', 'oppose', 'neither')),
	PRIMARY KEY (account_id, commander, kind, name)
);
