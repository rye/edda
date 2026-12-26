-- Owner: edd-accounts. Collectors that a signed-in user approved, and the commanders that
-- their journals name. Neither belongs to an account.
CREATE TABLE edd_account.collector (
	id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
	-- The first journal stream of the collector's state directory. Pairing it again keeps
	-- this row and its commanders.
	installation UUID NOT NULL UNIQUE,
	name TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 128 AND name !~ '[[:cntrl:]]'),
	-- NULL once the credential is revoked.
	token_hash BYTEA UNIQUE CHECK (length(token_hash) = 32),
	approved_by UUID NOT NULL REFERENCES edd_account.account,
	approved_at TIMESTAMPTZ NOT NULL DEFAULT now(),
	last_used_at TIMESTAMPTZ
);
CREATE INDEX collector_approved_by ON edd_account.collector (approved_by);

-- Anyone can edit a journal, so the name and the Frontier ID are only what the collector says.
CREATE TABLE edd_account.collector_commander (
	collector_id UUID NOT NULL REFERENCES edd_account.collector ON DELETE CASCADE,
	frontier_id TEXT NOT NULL CHECK (frontier_id ~ '^[A-Za-z0-9]{1,32}$'),
	name TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 64 AND name !~ '[[:cntrl:]]'),
	reported_at TIMESTAMPTZ NOT NULL DEFAULT now(),
	-- NULL until a person has answered, or if the commander was here before.
	is_accepted BOOLEAN,
	answered_by UUID REFERENCES edd_account.account,
	-- The API's ID of the commander, once events are accepted. No two collectors share one.
	commander TEXT UNIQUE CHECK (commander ~ '^[A-Za-z0-9._:-]{1,128}$'),
	-- The API keeps this commander's journal because of this row, not because of its settings.
	is_added BOOLEAN NOT NULL DEFAULT false CHECK (NOT is_added OR commander IS NOT NULL),
	PRIMARY KEY (collector_id, frontier_id)
);
CREATE INDEX collector_commander_answered_by ON edd_account.collector_commander (answered_by);
