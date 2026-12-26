-- $1: statements whose text is held, $2: those held from an Eddington process of the
-- collector's own login, whose text is the only one that may be planned,
-- $3: previous sample time, $4: longest text in bytes, $5: session limit.
SELECT /* edd-performance */
	pid,
	application_name,
	application_name LIKE 'edd-%' AND usename = session_user AND session_user = current_user AS own,
	query_id,
	clock_timestamp() AS sampled_at,
	coalesce(state = 'active', false) AS active,
	coalesce(state LIKE 'idle%' AND state_change > coalesce($3, clock_timestamp() - interval '5 seconds'), false) AS recent,
	query_start,
	greatest(0, coalesce(extract(epoch FROM clock_timestamp() - query_start) * 1000, 0))::float8 AS running_ms,
	greatest(0, extract(epoch FROM clock_timestamp() - xact_start) * 1000)::float8 AS transaction_ms,
	CASE WHEN state LIKE 'idle in transaction%' THEN
		greatest(0, extract(epoch FROM clock_timestamp() - state_change) * 1000)::float8
	END AS idle_in_transaction_ms,
	coalesce(state = 'active' AND wait_event_type = 'Lock', false) AS waiting,
	coalesce(state = 'active' AND (wait_event_type = 'IO'
		OR (wait_event_type = 'LWLock' AND wait_event = 'WALWrite')), false) AS storage_wait,
	-- The extension stops timing a call before its transaction commits, so time
	-- spent here is in no completed call.
	coalesce(state = 'active' AND (wait_event IN ('WalSync', 'WalWrite', 'WALWrite', 'SyncRep')
		OR query ~* '^\s*(commit|end|prepare\s+transaction)\M'), false) AS committing,
	CASE WHEN state = 'active' AND wait_event_type = 'Lock' THEN (pg_blocking_pids(pid))[1:8]
		ELSE '{}' END AS blocked_by,
	-- The server cuts text to one byte less than this setting, at a character.
	octet_length(query) >= least($4, pg_size_bytes(current_setting('track_activity_query_size')) - 4) AS truncated,
	CASE WHEN query_id <> ALL($1) OR (application_name LIKE 'edd-%' AND usename = session_user AND query_id <> ALL($2)) THEN
		left(query, $4)
	END AS query
FROM pg_stat_activity
WHERE datname = current_database() AND backend_type = 'client backend' AND pid <> pg_backend_pid()
ORDER BY coalesce(state = 'active', false) DESC, xact_start NULLS LAST, state_change DESC NULLS LAST
LIMIT $5