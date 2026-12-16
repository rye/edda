-- Cumulative counters of every user table. Sizes come from pg_class, because
-- pg_relation_size takes a lock and would wait behind a table rewrite. Temporary
-- tables are left out: autovacuum cannot reach them, and they end with their session.
SELECT /* edda-performance */
	s.relid::bigint AS id,
	s.schemaname || '.' || s.relname AS name,
	greatest(c.relpages, 0)::bigint * current_setting('block_size')::bigint AS bytes,
	s.n_live_tup AS live_rows,
	s.n_dead_tup AS dead_rows,
	s.n_mod_since_analyze AS modified_rows,
	coalesce(s.last_analyze, s.last_autoanalyze) IS NOT NULL AS analyzed,
	s.seq_scan AS scans,
	s.seq_tup_read AS scanned_rows
FROM pg_stat_user_tables s JOIN pg_class c ON c.oid = s.relid
WHERE c.relpersistence <> 't'
ORDER BY c.relpages DESC, s.n_live_tup DESC LIMIT 2000
