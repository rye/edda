SELECT coalesce(jsonb_object_agg(k.kind,
	jsonb_build_object('observed_at', s.observed_at, 'complete', s.complete,
		'ordinal', s.ordinal, 'root', s.root, 'scope_hash', s.scope_hash, 'source', s.source,
		'resumed_gap_ordinals', coalesce(s.data->'resumed_gap_ordinals', '0'::jsonb), 'data', s.data)),
	'{}'::jsonb)
FROM (VALUES ('import'), ('store')) AS k(kind)
CROSS JOIN LATERAL (
	SELECT root, scope_hash, source, ordinal, observed_at, complete, data
	FROM edda_galaxy.coverage_snapshot
	WHERE kind = k.kind
	ORDER BY observed_at DESC, id DESC
	LIMIT 1
) s
