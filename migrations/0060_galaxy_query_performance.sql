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

REVOKE ALL ON edda_galaxy.query_statement, edda_galaxy.query_component, edda_galaxy.query_window,
	edda_galaxy.query_window_summary, edda_galaxy.query_finding, edda_galaxy.query_collector_status FROM PUBLIC;
