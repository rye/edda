-- The only parameter is the maintenance status row as JSON text, or NULL when it is absent or unreadable.
WITH
-- import-classification:begin
maintenance AS (
	SELECT $1::text::jsonb AS status
), chain_state AS (
	SELECT status->>'phase' AS phase, status->>'tier' AS tier, status->>'etag' AS etag,
		status->'chain_state' AS state, status->'chain_state'->>'scope_hash' AS scope_hash
	FROM maintenance
	WHERE jsonb_typeof(status) = 'object'
), generation AS (
	SELECT DISTINCT g->>'artifact' AS artifact, g->>'kind' AS kind, g->>'etag' AS etag,
		(g->>'complete')::boolean AS complete, (g->>'nominal_cutoff')::timestamptz AS cutoff
	-- The newest generations, plus the newest of each kind: a truncated list or a status
	-- row from an earlier release still names the current full dump and bootstrap.
	FROM chain_state, jsonb_array_elements(CASE
		WHEN jsonb_typeof(state->'generations') = 'array' THEN state->'generations' ELSE '[]'::jsonb
	END || CASE
		WHEN jsonb_typeof(state->'latest_generations') = 'array' THEN state->'latest_generations' ELSE '[]'::jsonb
	END) AS g
), current_artifact AS (
	-- The artifact maintenance is downloading or importing now, if the chain already lists it.
	SELECT c.scope_hash, g.artifact
	FROM chain_state c
	JOIN generation g ON g.kind = c.tier AND g.etag = c.etag
	WHERE c.phase IN ('downloading', 'importing')
), superseded AS (
	-- Abandoned bootstraps, and incomplete rolling generations the chain already covers.
	-- Like current_artifact, these apply only to imports in the chain's own scope.
	SELECT scope_hash, jsonb_array_elements_text(CASE
		WHEN jsonb_typeof(state->'superseded_bootstraps') = 'array' THEN state->'superseded_bootstraps'
		ELSE '[]'::jsonb
	END) AS artifact
	FROM chain_state
	UNION
	SELECT c.scope_hash, g.artifact
	FROM chain_state c
	JOIN generation g ON g.kind IN ('day', 'week', 'month') AND NOT g.complete
		AND (c.state->'chain'->>'covered_until')::timestamptz >= g.cutoff
)
-- import-classification:end
, samples AS (
	SELECT p.*,
		lag(ordinal) OVER import_order AS previous_ordinal,
		lag(observed_at) OVER import_order AS previous_at,
		lag(source_position) OVER import_order AS previous_position,
		lag(source_total) OVER import_order AS previous_total,
		ntile(500) OVER import_order AS bucket
	FROM edda_galaxy.import_progress p
	WHERE observed_at >= now() - interval '7 days'
	WINDOW import_order AS (PARTITION BY root, scope_hash, source ORDER BY observed_at)
), downsampled AS (
	SELECT DISTINCT ON (root, scope_hash, source, bucket) *
	FROM samples
	ORDER BY root, scope_hash, source, bucket, observed_at DESC
), histories AS (
	SELECT root, scope_hash, source,
		jsonb_agg(jsonb_build_array(observed_at, selected, ordinal, database_bytes)
			ORDER BY observed_at) AS history,
		max(observed_at) AS latest_at
	FROM downsampled
	GROUP BY root, scope_hash, source
)
SELECT jsonb_build_object(
	'root', p.root, 'scope_hash', p.scope_hash, 'source', p.source,
	'classification',
		-- import-classification-case:begin
		CASE
			WHEN p.complete THEN 'complete'
			-- Samples arrive each minute while batches commit; telemetry retries back off to 10 minutes.
			WHEN p.observed_at >= now() - interval '30 minutes'
				OR (p.scope_hash, p.source) IN (SELECT scope_hash, artifact FROM current_artifact) THEN 'active'
			WHEN (p.scope_hash, p.source) IN (SELECT scope_hash, artifact FROM superseded) THEN 'superseded'
			ELSE 'stopped'
		END,
		-- import-classification-case:end
	'first_observed_at', (
		SELECT min(f.observed_at) FROM edda_galaxy.import_progress f
		WHERE (f.root, f.scope_hash, f.source) = (p.root, p.scope_hash, p.source)
	),
	'history', h.history,
	'latest', (to_jsonb(p) - ARRAY['root','scope_hash','source','bucket','previous_ordinal','previous_at',
			'previous_position','previous_total'])
		|| jsonb_build_object(
			'items_per_second', CASE
				WHEN NOT p.complete AND p.ordinal >= p.previous_ordinal AND p.observed_at > p.previous_at
				THEN (p.ordinal::numeric - p.previous_ordinal) /
					extract(epoch FROM p.observed_at - p.previous_at)
			END,
			'eta_seconds', CASE
				WHEN NOT p.complete AND p.ordinal >= p.previous_ordinal AND p.observed_at > p.previous_at
					AND p.source_total = p.previous_total AND p.source_position > p.previous_position
					AND p.source_position <= p.source_total AND p.previous_position >= 0
				THEN (p.source_total::numeric - p.source_position) *
					extract(epoch FROM p.observed_at - p.previous_at) /
					(p.source_position::numeric - p.previous_position)
			END
		)
)
FROM histories h
JOIN samples p ON (p.root, p.scope_hash, p.source, p.observed_at)
	= (h.root, h.scope_hash, h.source, h.latest_at)
ORDER BY p.observed_at DESC, p.root, p.scope_hash, p.source
