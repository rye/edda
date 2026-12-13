CREATE TABLE edda_galaxy.maintenance_lease (
	singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
	holder uuid NOT NULL,
	host text NOT NULL CHECK (host <> ''),
	expires_at timestamptz NOT NULL,
	fencing_token bigint NOT NULL CHECK (fencing_token > 0)
);

CREATE TABLE edda_galaxy.maintenance_status (
	singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
	phase text NOT NULL,
	tier text,
	etag text,
	last_modified timestamptz,
	bytes bigint CHECK (bytes >= 0),
	ordinal bigint CHECK (ordinal >= 0),
	next_poll timestamptz,
	last_error text,
	lease_holder uuid,
	chain_state jsonb NOT NULL DEFAULT 'null'
);

REVOKE ALL ON edda_galaxy.maintenance_lease, edda_galaxy.maintenance_status FROM PUBLIC;
