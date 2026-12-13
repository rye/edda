-- Classifies every import_progress source like the dashboard imports feed.
-- The only parameter is the maintenance status row as JSON text, or NULL.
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
, latest AS (
	SELECT DISTINCT ON (root, scope_hash, source) root, scope_hash, source, observed_at, complete
	FROM edda_galaxy.import_progress
	ORDER BY root, scope_hash, source, observed_at DESC
)
SELECT p.root, p.scope_hash, p.source,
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
	s.first_at, p.observed_at, s.samples
FROM latest p
CROSS JOIN LATERAL (
	SELECT min(f.observed_at) AS first_at, count(*) AS samples
	FROM edda_galaxy.import_progress f
	WHERE (f.root, f.scope_hash, f.source) = (p.root, p.scope_hash, p.source)
) s
ORDER BY p.root, p.scope_hash, p.source
