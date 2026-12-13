WITH input AS (
	SELECT * FROM jsonb_to_recordset($1) AS i(
		system_address text, body_id numeric, ring_name text, position jsonb, facts jsonb,
		counts jsonb, genuses jsonb
	)
), counts AS (
	SELECT DISTINCT ON (system_address, body_id) * FROM input WHERE counts IS NOT NULL
	ORDER BY system_address, body_id, (counts->>'at')::timestamptz DESC,
		(counts->>'source')::smallint DESC, counts->'value' DESC
), genera AS (
	SELECT DISTINCT ON (system_address, body_id) * FROM input WHERE genuses IS NOT NULL
	ORDER BY system_address, body_id, (genuses->>'at')::timestamptz DESC,
		(genuses->>'source')::smallint DESC, genuses->'value' DESC
), snapshots AS (
	SELECT system_address, body_id, c.ring_name,
		coalesce(c.position, g.position) AS position,
		coalesce(c.facts, '{}') || coalesce(g.facts, '{}') AS facts,
		c.counts->'value' AS counts, (c.counts->>'at')::timestamptz AS counts_at,
		(c.counts->>'source')::smallint AS counts_source,
		(g.genuses->>'at')::timestamptz AS genuses_at, (g.genuses->>'source')::smallint AS genuses_source,
		CASE WHEN g.genuses IS NOT NULL THEN ARRAY(SELECT jsonb_array_elements_text(g.genuses->'value')) END AS genuses
	FROM counts c FULL JOIN genera g USING (system_address, body_id)
)
INSERT INTO edda_galaxy.body_signal AS b (
	system_address, body_id, ring_name, x,y,z, body_type,sub_type,landable,gravity_g,
	atmosphere_type,surface_temperature_k,distance_to_arrival_ls,reserve_level,signal_counts,genuses,
	counts_at, counts_source, genuses_at, genuses_source
)
SELECT system_address, body_id, ring_name,
	(position->>0)::float8, (position->>1)::float8, (position->>2)::float8,
	facts->>'body_type', facts->>'sub_type', (facts->>'landable')::boolean, (facts->>'gravity_g')::float8,
	facts->>'atmosphere_type', (facts->>'surface_temperature_k')::float8,
	(facts->>'distance_to_arrival_ls')::float8, facts->>'reserve_level',
	counts, genuses, counts_at, counts_source, genuses_at, genuses_source
FROM snapshots ORDER BY system_address COLLATE "C", body_id
ON CONFLICT (system_address, body_id) DO UPDATE SET
	ring_name=coalesce(excluded.ring_name,b.ring_name),
	x=excluded.x, y=excluded.y, z=excluded.z,
	body_type=coalesce(excluded.body_type,b.body_type),
	sub_type=coalesce(excluded.sub_type,b.sub_type),
	landable=coalesce(excluded.landable,b.landable),
	gravity_g=coalesce(excluded.gravity_g,b.gravity_g),
	atmosphere_type=coalesce(excluded.atmosphere_type,b.atmosphere_type),
	surface_temperature_k=coalesce(excluded.surface_temperature_k,b.surface_temperature_k),
	distance_to_arrival_ls=coalesce(excluded.distance_to_arrival_ls,b.distance_to_arrival_ls),
	reserve_level=coalesce(excluded.reserve_level,b.reserve_level),
	(signal_counts, counts_at, counts_source, genuses, genuses_at, genuses_source) = (
		SELECT CASE WHEN take_counts THEN excluded.signal_counts ELSE b.signal_counts END,
			CASE WHEN take_counts THEN excluded.counts_at ELSE b.counts_at END,
			CASE WHEN take_counts THEN excluded.counts_source ELSE b.counts_source END,
			CASE WHEN take_genuses THEN excluded.genuses ELSE b.genuses END,
			CASE WHEN take_genuses THEN excluded.genuses_at ELSE b.genuses_at END,
			CASE WHEN take_genuses THEN excluded.genuses_source ELSE b.genuses_source END
		FROM (SELECT
			(excluded.counts_at IS NOT NULL AND (
			b.counts_at IS NULL OR
			(excluded.counts_at, excluded.counts_source, excluded.signal_counts) >
				(b.counts_at, b.counts_source, b.signal_counts) OR
			(excluded.counts_at=b.counts_at AND excluded.counts_source=2 AND b.counts_source=2
				AND excluded.signal_counts IS DISTINCT FROM b.signal_counts)
		)) AS take_counts,
			(excluded.genuses_at IS NOT NULL AND (
			b.genuses_at IS NULL OR
			(excluded.genuses_at, excluded.genuses_source, to_jsonb(excluded.genuses)) >
				(b.genuses_at, b.genuses_source, to_jsonb(b.genuses)) OR
			(excluded.genuses_at=b.genuses_at AND excluded.genuses_source=2 AND b.genuses_source=2
				AND excluded.genuses IS DISTINCT FROM b.genuses)
		)) AS take_genuses
		) AS winners
	)
WHERE (excluded.counts_at IS NOT NULL AND (b.counts_at IS NULL OR
		(excluded.counts_at,excluded.counts_source,excluded.signal_counts) >
		(b.counts_at,b.counts_source,b.signal_counts) OR
		(excluded.counts_at=b.counts_at AND excluded.counts_source=2 AND b.counts_source=2
			AND excluded.signal_counts IS DISTINCT FROM b.signal_counts)))
	OR (excluded.genuses_at IS NOT NULL AND (b.genuses_at IS NULL OR
		(excluded.genuses_at,excluded.genuses_source,to_jsonb(excluded.genuses)) >
		(b.genuses_at,b.genuses_source,to_jsonb(b.genuses)) OR
		(excluded.genuses_at=b.genuses_at AND excluded.genuses_source=2 AND b.genuses_source=2
			AND excluded.genuses IS DISTINCT FROM b.genuses)))
	-- Facts can arrive after the signals, such as a later scan in the same record.
	OR (coalesce(excluded.ring_name,b.ring_name), coalesce(excluded.body_type,b.body_type),
		coalesce(excluded.sub_type,b.sub_type), coalesce(excluded.landable,b.landable),
		coalesce(excluded.gravity_g,b.gravity_g), coalesce(excluded.atmosphere_type,b.atmosphere_type),
		coalesce(excluded.surface_temperature_k,b.surface_temperature_k),
		coalesce(excluded.distance_to_arrival_ls,b.distance_to_arrival_ls),
		coalesce(excluded.reserve_level,b.reserve_level))
	IS DISTINCT FROM (b.ring_name, b.body_type, b.sub_type, b.landable, b.gravity_g,
		b.atmosphere_type, b.surface_temperature_k, b.distance_to_arrival_ls, b.reserve_level)
