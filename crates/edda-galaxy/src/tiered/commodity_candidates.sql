-- Either retained baseline geometry or the unchanged EDDN geometry can win.
-- Candidate union must precede reconciliation: filtering only one representation
-- can miss a system whose winning position moved into the requested sphere.
WITH possible_systems AS MATERIALIZED (
	SELECT address FROM edda_galaxy_v1.system_index
	WHERE world=$1::edda_galaxy_v1.world
	AND public.cube_enlarge(public.cube(ARRAY[x,y,z]),0.0009765625,3)
		&& public.cube(ARRAY[$4-$7,$5-$7,$6-$7],ARRAY[$4+$7,$5+$7,$6+$7])
	UNION
	SELECT key FROM edda_galaxy_v1.legacy_overlay
	WHERE world=$1 AND kind='system' AND data ? 'coords'
	AND point((data->'coords'->>0)::float8,(data->'coords'->>1)::float8)
		<@ box(point($4-$7,$5-$7),point($4+$7,$5+$7))
	AND (data->'coords'->>2)::float8 BETWEEN $6-$7 AND $6+$7
)
SELECT c.market_id::text,c.system_address::text,c.station_name,c.observed_at::text,
	c.payload->'commodities'->$2 AS values,c.support,c.station_type,
	p.observed_at::text AS position_time,p.support AS position_support
FROM possible_systems s JOIN edda_market.current c ON c.system_address=s.address
	AND c.world=$1::edda_galaxy_v1.world AND c.kind='commodity'
JOIN edda_market.position p ON (p.world,p.market_id)=(c.world,c.market_id)
WHERE c.observed_at COLLATE "C">$3 COLLATE "C"
	AND (c.payload->'commodities'->$2->>'stock')::numeric >= $8::numeric
	AND ($9 OR lower(coalesce(c.station_type->>'value',''))
		NOT IN ('fleet carrier','fleetcarrier','drake-class carrier'))
	AND c.market_id COLLATE "C">$10 COLLATE "C"
-- Pagination is only a bounded transfer, never a nearest-result truncation.
ORDER BY c.market_id COLLATE "C" LIMIT 32
