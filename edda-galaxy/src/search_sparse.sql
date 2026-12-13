-- Complete market-first search for a bounded, demonstrably sparse commodity.
-- Recheck all indexed matches in this statement so concurrent ingestion cannot
-- make the strategy probe truncate a newer result set.
WITH station_candidates AS MATERIALIZED (
	-- Extract only the requested commodity once per station. A low spatial row
	-- estimate must not rescan and repeatedly detoast every complete market list.
	SELECT st.key,st.data->>'name' AS station_name,st.data->>'type' AS station_type,
	-- Include station capabilities for sell requests and capability-filtered buy requests.
	CASE WHEN $7::text IS NOT NULL OR $8::boolean OR $9::float8 IS NOT NULL OR $13::boolean
		THEN /* station capability fields */'{}'::jsonb
			|| jsonb_build_object('observed_at',/* station capability clocks */'{}'::jsonb)
		END AS capabilities,
	st.data->'position' AS position,
	st.data->'market'->>'system' AS market_system,
	st.data->'market'->'commodities'->$1 AS commodity,
	st.provenance->'v'->coalesce((st.provenance->'x'->>'market')::integer,0) AS market_provenance,
	st.provenance->'v'->coalesce((st.provenance->'x'->>'position')::integer,0) AS position_provenance
	FROM edda_galaxy.entity st
	WHERE st.world='live' AND st.kind='station'
	AND jsonb_path_query_array(st.data, '$.market.commodities ? (@.type() == "object").keyvalue().key'::jsonpath) ? $1
	AND (CASE WHEN $13::boolean THEN
		jsonb_typeof((st.data->'market'->'commodities'->$1)->'demand') = 'number'
		AND (st.data->'market'->'commodities'->$1)->'demand' >= to_jsonb($10::text::numeric)
		AND jsonb_typeof((st.data->'market'->'commodities'->$1)->'sellPrice') = 'number'
		AND (st.data->'market'->'commodities'->$1)->'sellPrice' > '0'::jsonb
	ELSE (st.data->'market'->'commodities'->$1->>'stock')::numeric >= $10::text::numeric END)
	AND ($11::bigint IS NULL OR ((st.provenance->'v'->coalesce((st.provenance->'x'->>'market')::integer,0))->>0)::timestamptz >= now()-($11::float8 * interval '1 second'))
	AND (lower(coalesce(st.data->>'type','')) NOT IN ('fleetcarrier','drake-class carrier')
	OR ($12 AND (st.provenance->'v'->coalesce((st.provenance->'x'->>'position')::integer,0))->>0 <= (st.provenance->'v'->coalesce((st.provenance->'x'->>'market')::integer,0))->>0))
	/* station capability filter */
), resolved AS (
	SELECT st.*,s.key AS system_address,s.data AS system,s.provenance AS system_provenance
	FROM station_candidates st JOIN edda_galaxy.entity s
	ON s.world='live' AND s.kind='system' AND s.key=st.position->>'systemAddress'
	WHERE st.position ? 'systemAddress' AND s.data ? 'coords'
	AND st.market_system=st.position->>'system'
	UNION ALL
	SELECT st.*,s.key AS system_address,s.data AS system,s.provenance AS system_provenance
	FROM station_candidates st JOIN edda_galaxy.entity s
	ON s.world='live' AND s.kind='system' AND s.data->>'name'=st.position->>'system'
	WHERE NOT(st.position ? 'systemAddress') AND s.data ? 'coords'
	AND st.market_system=st.position->>'system'
	AND (SELECT count(*) FROM (SELECT 1 FROM edda_galaxy.entity names
	WHERE names.world='live' AND names.kind='system'
	AND names.data->>'name'=st.position->>'system' LIMIT 2) names)=1
), matches AS (
	SELECT *,key AS market_id,market_provenance->>0 AS observed_at,
	sqrt(power((system->'coords'->>0)::float8-$2,2)+power((system->'coords'->>1)::float8-$3,2)+power((system->'coords'->>2)::float8-$4,2)) AS distance
	FROM resolved
	WHERE (system->'coords'->>0)::float8 BETWEEN $2-$5 AND $2+$5
	AND (system->'coords'->>1)::float8 BETWEEN $3-$5 AND $3+$5
	AND (system->'coords'->>2)::float8 BETWEEN $4-$5 AND $4+$5
)
SELECT jsonb_build_object('system_address',system_address,'system_name',system->>'name',
	'coords',system->'coords','distance_ly',distance,'market_id',market_id,
	'station_name',station_name,'station_type',station_type,
	'commodity',commodity,'stock',commodity->'stock','timestamp',observed_at,
	'provenance',market_provenance,'position_provenance',position_provenance,
	'system_provenance',(SELECT jsonb_object_agg(field,system_provenance->'v'->coalesce((system_provenance->'x'->>field)::integer,0)) FROM jsonb_object_keys(system) AS fields(field)),'coverage','partial')
	|| coalesce(capabilities,'{}'::jsonb)
	/* sell result fields */
FROM matches WHERE distance<=$5
ORDER BY CASE WHEN $13::boolean THEN commodity->'sellPrice' END DESC,
	distance,system_address,market_id LIMIT $6
