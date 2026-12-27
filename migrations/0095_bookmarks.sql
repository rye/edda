-- Owner: edd-accounts. Places that people keep, each for its account alone.
CREATE TABLE edd_account.bookmark (
	account_id UUID NOT NULL REFERENCES edd_account.account ON DELETE CASCADE,
	-- A system's address, that and the ID of a body, or the market ID of a station, which a
	-- carrier takes along to other systems.
	place TEXT NOT NULL CHECK (place ~ '^(system-[0-9]{1,20}|body-[0-9]{1,20}-[0-9]{1,5}|station-[0-9]{1,20})$'),
	-- What was known when it was saved. The catalog may never have had it.
	name TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 256),
	system_address TEXT CHECK (system_address ~ '^[0-9]{1,20}$'),
	system_name TEXT CHECK (length(system_name) BETWEEN 1 AND 256),
	-- Of the system, in light-years from Sol.
	position DOUBLE PRECISION[] CHECK (cardinality(position) = 3 AND array_position(position, NULL) IS NULL),
	-- What its owner wrote.
	title TEXT NOT NULL CHECK (length(title) BETWEEN 1 AND 100),
	note TEXT NOT NULL CHECK (length(note) <= 500),
	color TEXT NOT NULL CHECK (color ~ '^[a-z]{1,16}$'),
	tags TEXT[] NOT NULL CHECK (cardinality(tags) <= 12),
	added_at TIMESTAMPTZ NOT NULL DEFAULT now(),
	PRIMARY KEY (account_id, place)
);
