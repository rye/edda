WITH samples AS (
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
