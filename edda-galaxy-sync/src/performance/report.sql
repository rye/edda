-- Collector state, open findings and top statements as one JSON document.
-- Needs SELECT on the edda_galaxy.query_* tables only.
-- $1: hours of windows to total, $2: findings and statements to list,
-- $3: list and count only this rule, or NULL,
-- $4: list only this statement and the findings whose evidence names it, or NULL.
-- Statement ids are 64-bit, so they are returned as strings.
WITH open_finding AS (
	SELECT * FROM edda_galaxy.query_finding
	WHERE resolved_at IS NULL AND ($3::text IS NULL OR rule = $3)
		AND ($4::bigint IS NULL OR evidence ->> 'query_id' = $4::text
			OR evidence -> 'query_ids' @> to_jsonb($4::text))
), listed_finding AS (
	SELECT *, CASE severity WHEN 'critical' THEN 0 WHEN 'warning' THEN 1 ELSE 2 END AS position
	FROM open_finding ORDER BY position, impact DESC, rule, subject LIMIT $2
), recent AS (
	SELECT * FROM edda_galaxy.query_window WHERE window_end > now() - make_interval(hours => $1)
), total AS (
	SELECT coalesce(sum(statement_ms), 0) AS total_ms, count(*) AS windows,
		coalesce(sum(samples), 0) AS samples, coalesce(sum(stalled_samples), 0) AS stalled_samples,
		coalesce(max(longest_stall_samples), 0) AS longest_stall_samples,
		sum(checkpoints) AS checkpoints, sum(wal_writes) AS wal_writes, sum(wal_write_ms) AS wal_write_ms
	FROM edda_galaxy.query_window_summary WHERE window_end > now() - make_interval(hours => $1)
), statement AS (
	(SELECT query_id, toplevel, sum(calls) AS calls, sum(total_ms) AS total_ms, max(max_ms) AS max_ms,
		sum(rows) AS rows, sum(shared_read_blocks) AS read_blocks, sum(read_ms) AS read_ms,
		sum(temp_written_blocks) AS temp_blocks, sum(wal_bytes) AS wal_bytes,
		max(longest_running_ms) AS longest_running_ms, sum(lock_wait_samples) AS lock_wait_samples
	FROM recent WHERE $4::bigint IS NULL OR query_id = $4 GROUP BY query_id, toplevel
	ORDER BY sum(total_ms) DESC, query_id, toplevel LIMIT $2)
	UNION ALL
	-- A chosen statement without totals in the range still has its text and plan.
	SELECT query_id, true, 0, 0, NULL, 0, 0, NULL, 0, 0, NULL, 0
	FROM edda_galaxy.query_statement
	WHERE query_id = $4 AND NOT EXISTS (SELECT FROM recent WHERE recent.query_id = $4)
)
SELECT /* edda-performance */ jsonb_build_object(
	'collector', coalesce((
		SELECT jsonb_build_object(
			'state', state, 'detail', detail, 'skipped_rules', skipped_rules, 'updated_at', updated_at,
			'age_seconds', round(extract(epoch FROM now() - updated_at)),
			'reference_started_at', reference_started_at, 'last_window_start', last_window_start,
			'last_window_end', last_window_end,
			'last_window_age_seconds', round(extract(epoch FROM now() - last_window_end)),
			'window_seconds', window_seconds, 'omitted_statements', omitted_statements,
			'last_error', last_error, 'last_error_at', last_error_at
		) FROM edda_galaxy.query_collector_status
	), jsonb_build_object('state', 'never_ran')),
	'hours', $1,
	'windows', (SELECT windows FROM total),
	'storage', (
		SELECT jsonb_build_object(
			'samples', samples, 'stalled_samples', stalled_samples,
			'longest_stall_samples', longest_stall_samples, 'checkpoints', checkpoints,
			'wal_writes', wal_writes, 'wal_write_mean_ms', wal_write_ms / nullif(wal_writes, 0)
		) FROM total
	),
	'finding_counts', (
		SELECT jsonb_build_object(
			'critical', count(*) FILTER (WHERE severity = 'critical'),
			'warning', count(*) FILTER (WHERE severity = 'warning'),
			'info', count(*) FILTER (WHERE severity = 'info')
		) FROM open_finding
	),
	'findings', coalesce((
		SELECT jsonb_agg(jsonb_build_object(
			'rule', rule, 'subject', subject, 'severity', severity, 'impact', impact,
			'first_seen', first_seen, 'last_seen', last_seen, 'occurrences', occurrences,
			'evidence', evidence, 'explanation', explanation, 'suggestion', suggestion,
			-- A statement that never completed has no total, so it is rarely listed below.
			'statement', (SELECT text FROM edda_galaxy.query_statement s
				WHERE s.query_id = (evidence ->> 'query_id')::bigint)
		) ORDER BY position, impact DESC, rule, subject) FROM listed_finding
	), '[]'),
	'statements', coalesce((
		SELECT jsonb_agg(jsonb_build_object(
			'query_id', r.query_id::text, 'toplevel', r.toplevel, 'calls', r.calls,
			'total_ms', r.total_ms, 'mean_ms', r.total_ms / nullif(r.calls, 0), 'max_ms', r.max_ms,
			'share', CASE WHEN r.toplevel THEN r.total_ms / nullif(t.total_ms, 0) END,
			'rows', r.rows, 'read_blocks', r.read_blocks, 'read_ms', r.read_ms,
			'temp_written_bytes', r.temp_blocks * current_setting('block_size')::bigint,
			'wal_bytes', r.wal_bytes, 'longest_running_ms', r.longest_running_ms,
			'lock_wait_samples', r.lock_wait_samples, 'collector', s.collector, 'text', s.text,
			'components', coalesce(c.components, '[]'), 'ad_hoc', coalesce(c.ad_hoc, true),
			'plan', s.plan, 'plan_is_estimate', true, 'plan_at', s.plan_at, 'plan_note', s.plan_note
		) ORDER BY r.total_ms DESC, r.query_id, r.toplevel)
		FROM statement r CROSS JOIN total t
		JOIN edda_galaxy.query_statement s USING (query_id)
		LEFT JOIN LATERAL (
			SELECT jsonb_agg(component ORDER BY samples DESC, component) AS components,
				bool_and(component NOT LIKE 'edda-%') AS ad_hoc
			FROM edda_galaxy.query_component c WHERE c.query_id = r.query_id
		) c ON true
	), '[]')
) AS payload
