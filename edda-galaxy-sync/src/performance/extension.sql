-- How usable pg_stat_statements is in this database. One row, always.
SELECT /* edda-performance */
	quote_ident(n.nspname) AS schema,
	coalesce(current_setting('server_version_num')::integer >= 170000
		AND string_to_array(e.extversion, '.')::integer[] >= '{1,11}', false) AS current,
	coalesce((SELECT bool_and(has_function_privilege(p.oid, 'EXECUTE')) FROM pg_proc p
		WHERE p.pronamespace = n.oid AND p.proname = 'pg_stat_statements_reset'), false) AS can_reset,
	NOT pg_has_role(current_user, 'pg_read_all_stats', 'USAGE') AS blind,
	current_setting('track_io_timing') = 'off' AS no_io_timing,
	coalesce(current_setting('pg_stat_statements.track', true), 'all') <> 'all' AS top_only,
	pg_size_bytes(current_setting('track_activity_query_size')) < 4096 AS short_text
FROM (SELECT 1) one
LEFT JOIN pg_extension e ON e.extname = 'pg_stat_statements'
LEFT JOIN pg_namespace n ON n.oid = e.extnamespace
