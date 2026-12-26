-- One row for each kind of dump that can be requested, the longest first.
-- $1: the scheduled worker holds a current lease. $2: it keeps the queue, whatever it waits for.
-- $3: it takes requests now. $4: the maintenance status row as JSON text.
WITH dump AS (
	SELECT k.tier, k.position, to_jsonb(r) AS request, r.requested_at, r.started_at, r.outcome,
		s.status, s.status #> ARRAY['chain_state', 'dumps', k.tier] AS latest,
		-- The row of the month comes with its first request.
		r.tier IS NOT NULL OR ($2 AND has_column_privilege('edda_galaxy.spansh_request', 'tier', 'INSERT'))
			AS supported
	FROM (VALUES ('month', 1), ('week', 2), ('day', 3)) AS k(tier, position)
	CROSS JOIN (SELECT $4::text::jsonb AS status) AS s
	LEFT JOIN edda_galaxy.spansh_request r ON r.tier = k.tier
), judged AS (
	SELECT *, CASE
		WHEN requested_at IS NULL THEN 'ready'
		-- Nobody finishes a request that ran under an expired lease. The next worker starts
		-- it again, unless that has happened too often.
		WHEN started_at >= requested_at AND outcome = 'running' AND NOT $1 THEN
			CASE WHEN $2 AND (request->>'attempts')::integer < 3 THEN 'queued' ELSE 'interrupted' END
		WHEN started_at >= requested_at THEN outcome
		WHEN NOT $2 AND requested_at <= clock_timestamp() - interval '15 minutes' THEN 'expired'
		ELSE 'queued' END AS state
	FROM dump
)
SELECT jsonb_build_object(
	'tier', tier,
	'state', state,
	'can_request', $3 AND supported AND state NOT IN ('queued', 'running'),
	'requested_at', requested_at,
	'started_at', CASE WHEN started_at >= requested_at THEN started_at END,
	-- Earlier workers write neither of these, and leave what was there.
	'finished_at', CASE WHEN state NOT IN ('queued', 'running') AND finished_at >= started_at THEN finished_at END,
	'reason', CASE WHEN state = 'failed' AND finished_at >= started_at THEN request->>'reason' END,
	'latest', CASE WHEN jsonb_typeof(latest) = 'object' THEN latest || jsonb_build_object('imported_at',
		CASE WHEN (latest->>'imported')::boolean THEN coalesce(latest->>'imported_at', (
			SELECT to_jsonb(min(p.observed_at)) #>> '{}' FROM edda_galaxy.import_progress p
			WHERE p.source = latest->>'artifact' AND p.complete
				AND p.scope_hash = status #>> '{chain_state,scope_hash}'
		)) END) END,
	'progress', CASE
		WHEN $1 AND status->>'tier' = tier AND status->>'phase' IN ('downloading', 'held', 'importing')
			THEN jsonb_build_object('phase', status->>'phase')
				|| CASE status->>'phase' WHEN 'downloading' THEN jsonb_build_object(
					'bytes_received', status #> '{chain_state,bytes_received}',
					'bytes_total', status->'bytes') ELSE '{}' END
		WHEN state = 'running' THEN jsonb_build_object('phase', 'checking') END
)
FROM judged CROSS JOIN LATERAL (SELECT (request->>'finished_at')::timestamptz AS finished_at) AS f
ORDER BY position
