CREATE TABLE edda_galaxy.archive_receipt (
	scope_hash text NOT NULL,
	day date NOT NULL,
	family text NOT NULL,
	artifact_id text NOT NULL,
	duplicate_messages bigint NOT NULL CHECK (duplicate_messages >= 0),
	PRIMARY KEY (scope_hash, day, family)
);
