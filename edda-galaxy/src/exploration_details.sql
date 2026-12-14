-- What the returned bodies' own table lacks, one index probe per body and
-- relation. OFFSET 0 keeps the planner from joining the relations as a whole.
SELECT jsonb_build_object(
	'system_name',system.name,'system_population',system.population,
	'body_name',body.name,'sub_type',body.sub_type,'landable',/* landable */)
FROM unnest($1::text[],$2::text[]) WITH ORDINALITY AS visited(system_address,body_id,position)
LEFT JOIN LATERAL (
	SELECT nullif(data->>'name','') AS name,
		CASE WHEN data->'population' BETWEEN '0'::jsonb AND '9223372036854775807'::jsonb
			THEN data->'population' END AS population
	FROM edda_galaxy.entity
	WHERE world='live' AND kind='system' AND key=visited.system_address
	OFFSET 0
) system ON true
LEFT JOIN LATERAL (
	SELECT nullif(data->>'name','') AS name,nullif(data->>'subType','') AS sub_type
	FROM edda_galaxy.entity
	WHERE world='live' AND kind='body' AND key=visited.system_address||':'||visited.body_id
	OFFSET 0
) body ON true
ORDER BY visited.position
