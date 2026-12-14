-- Cumulative storage work of the whole server. PostgreSQL 18 counts WAL in
-- pg_stat_io; on 17 those columns are NULL.
SELECT /* edda-performance */
	sum(writes) FILTER (WHERE object = 'relation')::bigint AS relation_writes,
	sum(extends) FILTER (WHERE object = 'relation')::bigint AS relation_extends,
	sum(fsyncs) FILTER (WHERE object = 'relation')::bigint AS relation_fsyncs,
	sum(writes) FILTER (WHERE object = 'wal')::bigint AS wal_writes,
	sum(fsyncs) FILTER (WHERE object = 'wal')::bigint AS wal_fsyncs,
	(SELECT num_timed + num_requested FROM pg_stat_checkpointer) AS checkpoints,
	sum(write_time) FILTER (WHERE object = 'relation')::float8 AS relation_write_ms,
	sum(extend_time) FILTER (WHERE object = 'relation')::float8 AS relation_extend_ms,
	sum(fsync_time) FILTER (WHERE object = 'relation')::float8 AS relation_fsync_ms,
	sum(write_time) FILTER (WHERE object = 'wal')::float8 AS wal_write_ms,
	sum(fsync_time) FILTER (WHERE object = 'wal')::float8 AS wal_fsync_ms,
	(SELECT write_time FROM pg_stat_checkpointer) AS checkpoint_write_ms,
	(SELECT sync_time FROM pg_stat_checkpointer) AS checkpoint_sync_ms
FROM pg_stat_io
