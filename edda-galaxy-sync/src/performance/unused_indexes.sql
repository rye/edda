-- $1: smallest size in bytes. Unique, primary key, exclusion, replica identity
-- and other constraint indexes enforce something even when nothing scans them.
-- A partition's index cannot be dropped apart from its parent's.
SELECT /* edda-performance */
	s.schemaname || '.' || s.indexrelname AS name,
	s.schemaname || '.' || s.relname AS table_name,
	c.relpages::bigint * current_setting('block_size')::bigint AS bytes,
	f.first_seen AS watched_since
FROM pg_stat_user_indexes s
JOIN pg_index i ON i.indexrelid = s.indexrelid
JOIN pg_class c ON c.oid = s.indexrelid AND NOT c.relispartition
LEFT JOIN edda_galaxy.query_finding f ON f.rule = 'unused_index'
	AND f.subject = s.schemaname || '.' || s.indexrelname AND f.resolved_at IS NULL
WHERE s.idx_scan = 0 AND i.indisvalid AND i.indisready AND c.relpersistence <> 't'
	AND NOT (i.indisunique OR i.indisprimary OR i.indisexclusion OR i.indisreplident)
	AND NOT EXISTS (SELECT 1 FROM pg_constraint k WHERE k.conindid = i.indexrelid)
	AND c.relpages::bigint * current_setting('block_size')::bigint >= $1
ORDER BY c.relpages DESC, name LIMIT 50
