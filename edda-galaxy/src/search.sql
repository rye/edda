-- Resolve the spatial region before reading large station market documents.
-- The galaxy is thin along Y, so the X/Z column has the fewest other systems.
-- LATERAL fences keep each station lookup tied to an already nearby system.
WITH nearby AS MATERIALIZED (
	SELECT key,data,provenance,
		sqrt(power((data->'coords'->>0)::float8-$2,2)+power((data->'coords'->>1)::float8-$3,2)+power((data->'coords'->>2)::float8-$4,2)) AS distance
	FROM edda_galaxy.entity
	WHERE world='live' AND kind='system' AND data ? 'coords'
	AND point((data->'coords'->>0)::float8,(data->'coords'->>2)::float8)
		<@ box(point($2-$5,$4-$5),point($2+$5,$4+$5))
	AND (data->'coords'->>1)::float8 BETWEEN $3-$5 AND $3+$5
), regional AS MATERIALIZED (
	SELECT s.key AS system_address,s.data AS system,s.provenance AS system_provenance,s.distance,
		st.key AS market_id,st.data,st.provenance
	FROM nearby s
	CROSS JOIN LATERAL (
		SELECT st.key,st.data,st.provenance FROM edda_galaxy.entity st
		WHERE st.world='live' AND st.kind='station'
		AND st.data->'position'->>'systemAddress'=s.key
		OFFSET 0
	) st
	WHERE s.distance<=$5
	UNION ALL
	SELECT s.key,s.data,s.provenance,s.distance,st.key,st.data,st.provenance
	FROM nearby s
	CROSS JOIN LATERAL (
		-- Only two exact matches are needed to reject an ambiguous name.
		SELECT count(*) AS matches FROM (
			SELECT 1 FROM edda_galaxy.entity names
			WHERE names.world='live' AND names.kind='system'
			AND names.data->>'name'=s.data->>'name' LIMIT 2
		) names
	) unique_name
	CROSS JOIN LATERAL (
		SELECT st.key,st.data,st.provenance FROM edda_galaxy.entity st
		WHERE st.world='live' AND st.kind='station'
		AND st.data->'position'->>'system'=s.data->>'name'
		AND NOT(st.data->'position' ? 'systemAddress')
		OFFSET 0
	) st
	WHERE s.distance<=$5 AND unique_name.matches=1
), candidates AS MATERIALIZED (
	SELECT *,data->>'name' AS station_name,data->>'type' AS station_type,
		data->'market'->'commodities'->$1 AS commodity,
		provenance->'v'->coalesce((provenance->'x'->>'market')::integer,0) AS market_provenance,
		provenance->'v'->coalesce((provenance->'x'->>'position')::integer,0) AS position_provenance
	FROM regional st
	WHERE data->'market'->>'system'=data->'position'->>'system'
	AND jsonb_typeof(data->'market'->'commodities')='object'
	/* station capability filter */
), matches AS (
	SELECT *,market_provenance->>0 AS observed_at FROM candidates
	WHERE (CASE WHEN $13::boolean THEN
		jsonb_typeof(commodity->'demand') = 'number'
		AND commodity->'demand' >= to_jsonb($10::text::numeric)
		AND jsonb_typeof(commodity->'sellPrice') = 'number'
		AND commodity->'sellPrice' > '0'::jsonb
	ELSE (commodity->>'stock')::numeric >= $10::text::numeric END)
	AND ($11::bigint IS NULL OR (market_provenance->>0)::timestamptz >= now()-($11::float8 * interval '1 second'))
	AND (lower(coalesce(station_type,'')) NOT IN ('fleetcarrier','drake-class carrier')
		OR ($12 AND position_provenance->>0 <= market_provenance->>0))
)
SELECT jsonb_build_object('system_address',system_address,'system_name',system->>'name',
	'coords',system->'coords','distance_ly',distance,'market_id',market_id,
	'station_name',station_name,'station_type',station_type,
	'commodity',commodity,'stock',commodity->'stock','timestamp',observed_at,
	'provenance',market_provenance,'position_provenance',position_provenance,
	'system_provenance',(SELECT jsonb_object_agg(field,system_provenance->'v'->coalesce((system_provenance->'x'->>field)::integer,0)) FROM jsonb_object_keys(system) AS fields(field)),'coverage','partial')
	-- Include station capabilities for sell requests and capability-filtered buy requests.
	|| CASE WHEN $7::text IS NOT NULL OR $8::boolean OR $9::float8 IS NOT NULL OR $13::boolean
		THEN /* station capability fields */'{}'::jsonb
			|| jsonb_build_object('observed_at',/* station capability clocks */'{}'::jsonb)
		ELSE '{}'::jsonb END
	/* sell result fields */
FROM matches WHERE distance<=$5
ORDER BY CASE WHEN $13::boolean THEN commodity->'sellPrice' END DESC,
	distance,system_address,market_id LIMIT $6
