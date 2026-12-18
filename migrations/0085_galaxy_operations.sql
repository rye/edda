-- Operational state beside the typed `galaxy` schema: progress, status and the
-- map tiles. It replaces migrations 0036 to 0067 and 0082, which created, extended
-- and dropped the tables of an earlier layout.
CREATE SCHEMA edda_galaxy;
REVOKE ALL ON SCHEMA edda_galaxy FROM PUBLIC;
CREATE TABLE edda_galaxy.migration (
	version integer PRIMARY KEY,
	checksum text NOT NULL,
	shape jsonb NOT NULL
);

CREATE TABLE edda_galaxy.import_progress (
	root text NOT NULL,
	scope_hash text NOT NULL,
	observed_at timestamptz NOT NULL,
	source text NOT NULL,
	ordinal bigint NOT NULL,
	selected bigint NOT NULL,
	outside bigint NOT NULL,
	deferred bigint NOT NULL,
	complete boolean NOT NULL,
	skipped_future_patches bigint,
	source_position bigint,
	source_total bigint,
	root_free_bytes bigint,
	root_total_bytes bigint,
	database_volume_free_bytes bigint,
	database_volume_total_bytes bigint,
	database_bytes bigint,
	PRIMARY KEY (root, scope_hash, source, observed_at)
);

CREATE TABLE edda_galaxy.coverage_snapshot (
	id bigserial PRIMARY KEY,
	kind text NOT NULL CHECK (kind IN ('import', 'store')),
	root text,
	scope_hash text,
	source text,
	ordinal bigint,
	observed_at timestamptz NOT NULL,
	complete boolean NOT NULL,
	data jsonb NOT NULL CHECK (octet_length(data::text) <= 4194304)
);
CREATE INDEX coverage_snapshot_kind_time ON edda_galaxy.coverage_snapshot (kind, observed_at DESC);

-- Private continuation of the category tallies hidden by the top-32 view.
CREATE TABLE edda_galaxy.coverage_import_categories (
	snapshot_id bigint PRIMARY KEY REFERENCES edda_galaxy.coverage_snapshot(id) ON DELETE CASCADE,
	data jsonb NOT NULL CHECK (octet_length(data::text) <= 4194304)
);

CREATE TABLE edda_galaxy.write_timing (
	window_start timestamptz NOT NULL,
	window_end timestamptz NOT NULL CHECK (window_end = window_start + interval '60 seconds'),
	process text NOT NULL CHECK (octet_length(process) BETWEEN 1 AND 128),
	root text NOT NULL CHECK (octet_length(root) BETWEEN 1 AND 4096),
	source_kind text NOT NULL CHECK (source_kind IN ('eddn', 'import')),
	phase text NOT NULL CHECK (octet_length(phase) BETWEEN 1 AND 32),
	count bigint NOT NULL CHECK (count > 0),
	rows bigint NOT NULL CHECK (rows >= 0),
	total_micros bigint NOT NULL CHECK (total_micros >= 0),
	max_micros bigint NOT NULL CHECK (max_micros >= 0),
	p50_micros bigint NOT NULL CHECK (p50_micros BETWEEN 0 AND max_micros),
	p95_micros bigint NOT NULL CHECK (p95_micros BETWEEN p50_micros AND max_micros),
	errors bigint NOT NULL CHECK (errors BETWEEN 0 AND count),
	histogram bigint[] NOT NULL CHECK (
		array_ndims(histogram) = 1 AND array_lower(histogram, 1) = 1
		AND cardinality(histogram) = 32 AND array_position(histogram, NULL) IS NULL
		AND 0 <= ALL(histogram)
	),
	PRIMARY KEY (window_start, process, source_kind, phase)
);

CREATE INDEX galaxy_write_timing_window_end ON edda_galaxy.write_timing (window_end DESC);

-- EDDN archive files replayed to fill capture gaps.
CREATE TABLE edda_galaxy.archive_receipt (
	scope_hash text NOT NULL,
	day date NOT NULL,
	family text NOT NULL,
	artifact_id text NOT NULL,
	duplicate_messages bigint NOT NULL CHECK (duplicate_messages >= 0),
	PRIMARY KEY (scope_hash, day, family)
);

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

-- Snapshot generations of the galaxy explorer's X/Z tile quadtree. Readers
-- name a generation in every tile read, so a view never mixes two.
CREATE TABLE edda_galaxy.explorer_generation (
	generation bigint PRIMARY KEY CHECK (generation > 0),
	started_at timestamptz NOT NULL,
	completed_at timestamptz,
	format smallint NOT NULL CHECK (format > 0),
	status text NOT NULL CHECK (status IN ('building', 'ready')),
	manifest jsonb NOT NULL DEFAULT '{}'
);

-- One gzip payload per tile. Fixed-width columns come first.
CREATE TABLE edda_galaxy.explorer_tile (
	generation bigint NOT NULL,
	systems bigint NOT NULL CHECK (systems >= 0),
	x integer NOT NULL CHECK (x >= 0),
	z integer NOT NULL CHECK (z >= 0),
	level smallint NOT NULL CHECK (level BETWEEN 0 AND 13),
	kind smallint NOT NULL CHECK (kind IN (1, 2)),
	payload bytea NOT NULL,
	PRIMARY KEY (generation, level, x, z)
);
-- The payload is already compressed.
ALTER TABLE edda_galaxy.explorer_tile ALTER COLUMN payload SET STORAGE EXTERNAL;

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
	-- Per-kind outcome totals, retained message counts and spool usage, replaced
	-- whole at every status publication.
	outcomes jsonb CHECK (
		outcomes IS NULL
		OR (jsonb_typeof(outcomes) = 'object' AND octet_length(outcomes::text) <= 65536)
	),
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

-- Statements the query performance collector has seen. The text holds no
-- literal values: every constant is replaced before it is stored. The plan is
-- a reduced generic estimate whose expressions went through the same scrubber.
CREATE TABLE edda_galaxy.query_statement (
	query_id bigint PRIMARY KEY,
	first_seen timestamptz NOT NULL,
	last_seen timestamptz NOT NULL CHECK (last_seen >= first_seen),
	plan_at timestamptz,
	-- The collector's own statements are recorded but never become findings.
	collector boolean NOT NULL DEFAULT false,
	text text NOT NULL CHECK (octet_length(text) <= 8192),
	plan jsonb CHECK (plan IS NULL OR (jsonb_typeof(plan) = 'object' AND octet_length(plan::text) <= 32768)),
	plan_note text CHECK (octet_length(plan_note) <= 512)
);
CREATE INDEX galaxy_query_statement_seen ON edda_galaxy.query_statement (last_seen);

-- Which components were seen running a statement, from session samples.
CREATE TABLE edda_galaxy.query_component (
	query_id bigint NOT NULL REFERENCES edda_galaxy.query_statement (query_id) ON DELETE CASCADE,
	samples bigint NOT NULL CHECK (samples >= 0),
	first_seen timestamptz NOT NULL,
	last_seen timestamptz NOT NULL CHECK (last_seen >= first_seen),
	component text NOT NULL CHECK (octet_length(component) BETWEEN 1 AND 64),
	PRIMARY KEY (query_id, component)
);

-- What each statement did in one window. Completed-call counters are deltas
-- of pg_stat_statements; the last three columns come from session samples and
-- also cover calls that never completed.
CREATE TABLE edda_galaxy.query_window (
	window_start timestamptz NOT NULL,
	window_end timestamptz NOT NULL CHECK (window_end > window_start),
	query_id bigint NOT NULL REFERENCES edda_galaxy.query_statement (query_id) ON DELETE CASCADE,
	calls bigint NOT NULL CHECK (calls >= 0),
	total_ms double precision NOT NULL CHECK (total_ms >= 0),
	-- NULL when the maximum cannot be attributed to this window.
	max_ms double precision CHECK (max_ms >= 0),
	rows bigint NOT NULL CHECK (rows >= 0),
	shared_hit_blocks bigint NOT NULL CHECK (shared_hit_blocks >= 0),
	shared_read_blocks bigint NOT NULL CHECK (shared_read_blocks >= 0),
	read_ms double precision NOT NULL CHECK (read_ms >= 0),
	temp_read_blocks bigint NOT NULL CHECK (temp_read_blocks >= 0),
	temp_written_blocks bigint NOT NULL CHECK (temp_written_blocks >= 0),
	wal_bytes bigint NOT NULL CHECK (wal_bytes >= 0),
	longest_running_ms double precision CHECK (longest_running_ms >= 0),
	running_samples integer NOT NULL CHECK (running_samples >= 0),
	lock_wait_samples integer NOT NULL CHECK (lock_wait_samples >= 0),
	-- False for a statement run inside a function or trigger, whose time is
	-- already part of its caller's.
	toplevel boolean NOT NULL,
	PRIMARY KEY (query_id, toplevel, window_end)
);
CREATE INDEX galaxy_query_window_end ON edda_galaxy.query_window (window_end);

-- One row per window: all statement time, storage stalls seen in session
-- samples, and the server's storage counters. A counter is NULL when the server
-- does not report it or it was reset within the window.
CREATE TABLE edda_galaxy.query_window_summary (
	window_end timestamptz PRIMARY KEY,
	window_start timestamptz NOT NULL CHECK (window_start < window_end),
	-- Every top-level statement, including those left out of query_window.
	statement_ms double precision NOT NULL CHECK (statement_ms >= 0),
	samples integer NOT NULL CHECK (samples >= 0),
	-- Samples in which unrelated sessions waited on storage together, and the
	-- longest consecutive run of them.
	stalled_samples integer NOT NULL CHECK (stalled_samples BETWEEN 0 AND samples),
	longest_stall_samples integer NOT NULL CHECK (longest_stall_samples BETWEEN 0 AND stalled_samples),
	relation_writes bigint CHECK (relation_writes >= 0),
	relation_write_ms double precision CHECK (relation_write_ms >= 0),
	relation_extends bigint CHECK (relation_extends >= 0),
	relation_extend_ms double precision CHECK (relation_extend_ms >= 0),
	relation_fsyncs bigint CHECK (relation_fsyncs >= 0),
	relation_fsync_ms double precision CHECK (relation_fsync_ms >= 0),
	wal_writes bigint CHECK (wal_writes >= 0),
	wal_write_ms double precision CHECK (wal_write_ms >= 0),
	wal_fsyncs bigint CHECK (wal_fsyncs >= 0),
	wal_fsync_ms double precision CHECK (wal_fsync_ms >= 0),
	checkpoints bigint CHECK (checkpoints >= 0),
	checkpoint_write_ms double precision CHECK (checkpoint_write_ms >= 0),
	checkpoint_sync_ms double precision CHECK (checkpoint_sync_ms >= 0)
);

CREATE TABLE edda_galaxy.query_finding (
	first_seen timestamptz NOT NULL,
	last_seen timestamptz NOT NULL CHECK (last_seen >= first_seen),
	resolved_at timestamptz,
	-- Estimated milliseconds of database work, used only to order findings.
	impact double precision NOT NULL CHECK (impact >= 0),
	occurrences integer NOT NULL DEFAULT 1 CHECK (occurrences > 0),
	missed_windows smallint NOT NULL DEFAULT 0 CHECK (missed_windows >= 0),
	rule text NOT NULL CHECK (octet_length(rule) BETWEEN 1 AND 32),
	subject text NOT NULL CHECK (octet_length(subject) BETWEEN 1 AND 256),
	severity text NOT NULL CHECK (severity IN ('info', 'warning', 'critical')),
	evidence jsonb NOT NULL CHECK (jsonb_typeof(evidence) = 'object' AND octet_length(evidence::text) <= 4096),
	explanation text NOT NULL CHECK (octet_length(explanation) BETWEEN 1 AND 1024),
	suggestion text NOT NULL CHECK (octet_length(suggestion) BETWEEN 1 AND 1024),
	PRIMARY KEY (rule, subject)
);

CREATE TABLE edda_galaxy.query_collector_status (
	singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
	updated_at timestamptz NOT NULL,
	-- Start of the current uninterrupted series of windows.
	reference_started_at timestamptz,
	last_window_start timestamptz,
	last_window_end timestamptz,
	last_error_at timestamptz,
	window_seconds integer NOT NULL CHECK (window_seconds > 0),
	omitted_statements integer NOT NULL DEFAULT 0 CHECK (omitted_statements >= 0),
	state text NOT NULL CHECK (state IN (
		'starting', 'collecting', 'extension_missing', 'extension_outdated',
		'not_preloaded', 'permission_denied'
	)),
	-- Rules whose facts the server refused in the last window.
	skipped_rules text[] NOT NULL DEFAULT '{}' CHECK (cardinality(skipped_rules) <= 32),
	detail text CHECK (octet_length(detail) <= 1024),
	last_error text CHECK (octet_length(last_error) <= 512)
);

REVOKE ALL ON ALL TABLES IN SCHEMA edda_galaxy FROM PUBLIC;
REVOKE ALL ON ALL SEQUENCES IN SCHEMA edda_galaxy FROM PUBLIC;
-- A deployment with a restricted reader lets it read the map tiles. Others can use
-- `grant_reader`.
DO $$
DECLARE reader_name text;
BEGIN
	IF to_regclass('edda_runtime.role_binding') IS NOT NULL THEN
		EXECUTE 'SELECT roles->>''public_reader'' FROM edda_runtime.role_binding WHERE singleton' INTO reader_name;
		IF reader_name IS NOT NULL THEN
			IF NOT EXISTS (
				SELECT 1 FROM pg_roles WHERE rolname=reader_name
					AND NOT (rolsuper OR rolcreatedb OR rolcreaterole OR rolreplication OR rolbypassrls)
			) THEN
				RAISE EXCEPTION 'unsafe galaxy reader role';
			END IF;
			EXECUTE format('GRANT USAGE ON SCHEMA edda_galaxy TO %I', reader_name);
			EXECUTE format('GRANT SELECT ON edda_galaxy.explorer_generation, edda_galaxy.explorer_tile TO %I', reader_name);
		END IF;
	END IF;
END $$;
