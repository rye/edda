-- The latest published projection checkpoint of each EDDN worker, identified
-- by its host and spool root, so a reader without access to the worker's spool
-- can report queue health. Two hosts may use the same spool path.
CREATE TABLE edda_galaxy.eddn_worker_status (
	host text NOT NULL CHECK (octet_length(host) BETWEEN 1 AND 255),
	root text NOT NULL CHECK (octet_length(root) BETWEEN 1 AND 4096),
	scope_hash text NOT NULL CHECK (octet_length(scope_hash) BETWEEN 1 AND 128),
	ack bigint NOT NULL CHECK (ack >= 0),
	captured_through bigint NOT NULL CHECK (captured_through >= ack),
	listener jsonb CHECK (
		listener IS NULL OR (jsonb_typeof(listener) = 'object' AND octet_length(listener::text) <= 8192)
	),
	started_at timestamptz NOT NULL,
	updated_at timestamptz NOT NULL,
	PRIMARY KEY (host, root)
);

CREATE INDEX galaxy_eddn_worker_status_updated ON edda_galaxy.eddn_worker_status (updated_at DESC);

-- Recent projection outcomes at or below each worker's ACK. The worker keeps
-- only a fixed number of the newest sequences per worker. Raw payloads are not
-- retained: the excerpt holds bounded scalar message fields.
CREATE TABLE edda_galaxy.eddn_recent_outcome (
	host text NOT NULL,
	root text NOT NULL,
	sequence bigint NOT NULL CHECK (sequence > 0),
	recorded_at timestamptz NOT NULL,
	gateway_at timestamptz,
	schema_ref text CHECK (octet_length(schema_ref) <= 256),
	classification text NOT NULL CHECK (octet_length(classification) BETWEEN 1 AND 64),
	system_name text CHECK (octet_length(system_name) <= 256),
	report jsonb NOT NULL CHECK (octet_length(report::text) <= 8192),
	excerpt jsonb NOT NULL CHECK (jsonb_typeof(excerpt) = 'object' AND octet_length(excerpt::text) <= 16384),
	PRIMARY KEY (host, root, sequence),
	FOREIGN KEY (host, root) REFERENCES edda_galaxy.eddn_worker_status (host, root) ON DELETE CASCADE
);

REVOKE ALL ON edda_galaxy.eddn_worker_status, edda_galaxy.eddn_recent_outcome FROM PUBLIC;
